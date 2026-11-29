//! The "Patterns" tab: live-code patterns, browse the library, play GIFT CSV animations and
//! watch everything in 3D.

use egui::{Color32, Key, KeyboardShortcut, Modifiers, RichText, Ui};

use crate::app::{NarrowView, XmasApp};
use crate::files::Purpose;
use crate::playback::Source;
use crate::viewer::Overlay;

const RUN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);

impl XmasApp {
    pub fn patterns_tab(&mut self, ui: &mut Ui) {
        if ui.input_mut(|i| i.consume_shortcut(&RUN)) {
            self.run_editor();
        }
        if ui.input_mut(|i| i.consume_shortcut(&SAVE)) {
            self.save_editor_pattern();
        }
        if self.narrow {
            egui::CentralPanel::default().show(ui, |ui| {
                let h = (ui.ctx().content_rect().height() * 0.42).max(200.0);
                ui.allocate_ui(egui::vec2(ui.available_width(), h), |ui| self.viewer_ui(ui));
                self.player_bar(ui);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.s.narrow_view, NarrowView::Code, "✏ Code");
                    ui.selectable_value(&mut self.s.narrow_view, NarrowView::Library, "📚 Library");
                    ui.selectable_value(&mut self.s.narrow_view, NarrowView::Player, "🎞 Files");
                });
                match self.s.narrow_view {
                    NarrowView::Code => self.code_panel(ui),
                    NarrowView::Library => {
                        egui::ScrollArea::vertical().show(ui, |ui| self.library_list(ui));
                    }
                    NarrowView::Player => self.files_panel(ui),
                }
            });
        } else {
            egui::Panel::left("code_panel").resizable(true).default_size(500.0).min_size(320.0).show(ui, |ui| {
                self.code_panel(ui);
            });
            egui::CentralPanel::default().show(ui, |ui| {
                egui::Panel::bottom("player").show(ui, |ui| {
                    ui.add_space(4.0);
                    self.player_bar(ui);
                    ui.add_space(2.0);
                });
                self.viewer_ui(ui);
            });
        }
    }

    fn viewer_ui(&mut self, ui: &mut Ui) {
        let caption = {
            let mut c = self.playback.name();
            if !self.project.has_positions() {
                c.push_str("  ·  tree not scanned: placeholder cone");
            }
            if self.playback.is_script() && self.playback.playing {
                c.push_str(&format!("  ·  {:.1} ms/frame", self.playback.frame_ms));
            }
            c
        };
        let colors = self.playback.colors.clone();
        self.s.viewer.show(ui, &self.positions, &colors, &Overlay { caption: Some(caption), ..Default::default() });
    }

    fn player_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let playing = self.playback.playing;
            if ui.button(if playing { "⏸" } else { "▶" }).on_hover_text("Play / pause").clicked() {
                if self.playback.has_source() {
                    self.playback.playing = !playing;
                } else {
                    self.run_editor();
                }
            }
            if ui.button("⏮").on_hover_text("Restart").clicked() {
                self.playback.restart();
            }
            let mut t = self.playback.time;
            let max = self.playback.duration().unwrap_or(10.0).max(t).max(0.1);
            let slider = egui::Slider::new(&mut t, 0.0..=max).show_value(false);
            if ui.add_sized([if self.narrow { 120.0 } else { 220.0 }, 18.0], slider).changed() {
                self.playback.seek(t);
            }
            ui.label(RichText::new(format!("{:.1}s", self.playback.time)).monospace());
            ui.label("Speed");
            ui.add(egui::DragValue::new(&mut self.playback.speed).range(0.1..=8.0).speed(0.02).suffix("×"));
            let mut fps = self.playback.fps();
            ui.label("FPS");
            if ui.add(egui::DragValue::new(&mut fps).range(1.0..=120.0).speed(0.2)).changed() {
                self.playback.set_fps(fps);
                if matches!(self.playback.source, Source::Frames(_)) {
                    self.s.csv_fps = fps;
                }
            }
            if self.narrow {
                ui.end_row();
            } else {
                ui.separator();
            }
            for (label, yaw, pitch) in [("Front", 0.0, 8.0), ("Side", 90.0, 8.0), ("Top", 0.0, 80.0)] {
                if ui.small_button(label).clicked() {
                    self.s.viewer.set_view(yaw, pitch);
                }
            }
            ui.toggle_value(&mut self.s.viewer.auto_rotate, "⟳").on_hover_text("Rotate the view");
            if self.narrow {
                ui.end_row();
            }
            ui.add(egui::Slider::new(&mut self.s.viewer.glow, 0.3..=2.5).show_value(false).text("glow"));
        });
    }

    fn code_panel(&mut self, ui: &mut Ui) {
        let p = self.editor_pattern();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&p.name).strong().size(15.0));
            if ui.button("▶ Run").on_hover_text("Ctrl+Enter").clicked() {
                self.run_editor();
            }
            if ui.button("💾 Save").on_hover_text("Save to your pattern library (Ctrl+S)").clicked() {
                self.save_editor_pattern();
            }
            ui.menu_button("📚 Library", |ui| {
                ui.set_min_width(320.0);
                egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| self.library_list(ui));
            });
            ui.menu_button("☰", |ui| {
                if ui.button("➕ New pattern").clicked() {
                    self.s.code = NEW_PATTERN.to_string();
                    self.run_editor();
                    ui.close();
                }
                if ui.button("📂 Open .rhai file…").clicked() {
                    self.files.open(Purpose::Pattern, &self.ctx);
                    ui.close();
                }
                if ui.button("💾 Download .rhai file…").clicked() {
                    let name = p.file_name();
                    self.files.save(name, p.to_source().into_bytes());
                    ui.close();
                }
                if ui.button("⬇ Export GIFT CSV…").on_hover_text("Render the pattern's duration to a CSV animation").clicked() {
                    self.export_editor_csv();
                    ui.close();
                }
                if ui
                    .button("🏠 Send to Home Assistant app")
                    .on_hover_text("Play it at full speed from the xmastree app in Home Assistant (set up in the Tree tab)")
                    .clicked()
                {
                    let src = self.editor_pattern().to_source();
                    let name = self.editor_pattern().name;
                    // Send the tree along, so the pattern has LEDs to play on.
                    let mut reqs = Vec::new();
                    if self.has_real_controllers() {
                        reqs.push(("PUT", "/api/tree".to_string(), Some(self.project.to_yaml())));
                    }
                    reqs.push(("PUT", "/api/patterns".to_string(), Some(src)));
                    self.send_to_ha_app(
                        &format!("Sent '{name}' to the Home Assistant app: pick it as an effect of the Xmas tree light"),
                        reqs,
                    );
                    ui.close();
                }
                if ui
                    .button("🏠 Export to Home Assistant / WLED…")
                    .on_hover_text("A Home Assistant script, or WLED presets that run on the controller")
                    .clicked()
                {
                    self.export.open = true;
                    ui.close();
                }
                if ui.button("🎞 Play a CSV animation…").clicked() {
                    self.files.open(Purpose::Animation, &self.ctx);
                    ui.close();
                }
            });
            if ui.button("📖 Guide").clicked() {
                self.show_guide = !self.show_guide;
            }
            ui.checkbox(&mut self.s.live_coding, "Live").on_hover_text("Re-run automatically while typing");
        });
        if !p.description.is_empty() {
            ui.label(RichText::new(&p.description).weak());
        }

        // Error and log first so the editor can take the remaining height.
        let error = self.editor.error.clone();
        let log_lines = self.playback.log.len();
        let footer_h = if error.is_some() { 60.0 } else { 0.0 } + if self.editor.show_log { 110.0 } else { 24.0 };
        let editor_h = (ui.available_height() - footer_h).max(160.0);
        let error_line = error.as_ref().and_then(|e| e.line);
        ui.allocate_ui(egui::vec2(ui.available_width(), editor_h), |ui| {
            let rows = ((editor_h / 17.0) as usize).max(8);
            let resp = crate::editor::code_editor(ui, &mut self.s.code, error_line, "code", rows);
            if resp.changed() {
                self.editor.last_edit = Some(self.now);
            }
        });
        if let Some(e) = error {
            egui::Frame::new().fill(Color32::from_rgba_unmultiplied(150, 30, 30, 90)).inner_margin(6.0).show(ui, |ui| {
                ui.label(RichText::new(e.to_string()).color(Color32::from_rgb(255, 200, 200)));
            });
        }
        ui.horizontal(|ui| {
            let label = if log_lines > 0 { format!("Console ({log_lines})") } else { "Console".to_string() };
            ui.toggle_value(&mut self.editor.show_log, label);
            if self.editor.show_log && ui.small_button("Clear").clicked() {
                self.playback.log.clear();
            }
        });
        if self.editor.show_log {
            egui::ScrollArea::vertical().max_height(90.0).stick_to_bottom(true).show(ui, |ui| {
                for l in &self.playback.log {
                    ui.label(RichText::new(l).monospace().small());
                }
                if self.playback.log.is_empty() {
                    ui.label(RichText::new("print(...) output appears here").weak());
                }
            });
        }
    }

    fn library_list(&mut self, ui: &mut Ui) {
        let mut open = None;
        let mut delete = None;
        let mut last_builtin = None;
        for p in self.library.clone() {
            if last_builtin != Some(p.builtin) {
                ui.label(RichText::new(if p.builtin { "Examples" } else { "Your patterns" }).strong());
                last_builtin = Some(p.builtin);
            }
            ui.horizontal(|ui| {
                let r = ui.selectable_label(false, &p.name);
                if !p.description.is_empty() {
                    r.clone().on_hover_text(&p.description);
                }
                if r.clicked() {
                    open = Some(p.clone());
                    ui.close();
                }
                if !p.builtin && ui.small_button("🗑").on_hover_text("Delete").clicked() {
                    delete = Some(p.name.clone());
                }
            });
        }
        if let Some(p) = open {
            self.open_pattern(&p);
        }
        if let Some(name) = delete {
            self.delete_pattern(&name);
        }
    }

    fn files_panel(&mut self, ui: &mut Ui) {
        ui.label("Play animations made for Matt Parker's tree (GIFT CSV: FRAME_ID,R_0,G_0,B_0,…).");
        ui.horizontal_wrapped(|ui| {
            if ui.button("🎞 Open CSV animation…").clicked() {
                self.files.open(Purpose::Animation, &self.ctx);
            }
            if ui.button("⬇ Export pattern as CSV").clicked() {
                self.export_editor_csv();
            }
            if ui.button("📂 Open .rhai pattern…").clicked() {
                self.files.open(Purpose::Pattern, &self.ctx);
            }
        });
        if let Source::Frames(a) = &self.playback.source {
            ui.label(format!("{}: {} frames, {} LEDs, {:.1}s at {} fps", a.name, a.frame_count(), a.led_count, a.duration(), a.fps));
            if ui.button("Back to the code").clicked() {
                self.run_editor();
            }
        }
    }
}

const NEW_PATTERN: &str = "// name: My pattern
// description: Describe what it looks like.
// fps: 30
// duration: 10

// Runs for every LED, every frame. led.x/y/z: position, led.h: height 0..1,
// led.a: angle around the trunk 0..1, t: seconds. Return a colour.
fn pixel(led, t) {
    hsv(led.h + t * 0.2, 1.0, wave(led.a + t * 0.5))
}
";
