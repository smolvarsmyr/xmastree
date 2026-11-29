//! "Export to Home Assistant / WLED": turn the editor's pattern into a Home Assistant script
//! that plays it on the controllers, or into WLED presets that run on the controller itself.

use std::sync::{Arc, Mutex};

use egui::{Color32, RichText};
use xmastree_core::ha_script::{self, ScriptOptions, Target};
use xmastree_core::wled_presets::{MAX_FPS, PresetOptions, build};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    HaScript,
    WledPresets,
}

use crate::app::XmasApp;
use crate::output::TextSlot;

pub struct ExportState {
    pub open: bool,
    pub format: ExportFormat,
    /// Home Assistant script: keep looping until stopped.
    pub looped: bool,
    /// The last exported script, for the copy button.
    pub script: Option<String>,
    pub still: bool,
    /// Still picture: moment of the pattern to capture.
    pub at: f32,
    pub seconds: f32,
    pub fps: f32,
    pub first_id: u32,
    /// Existing `presets.json` per controller index (read so they are kept).
    pub existing: Vec<(usize, TextSlot)>,
    pub report: Vec<(bool, String)>,
}

impl Default for ExportState {
    fn default() -> Self {
        Self {
            open: false,
            format: ExportFormat::HaScript,
            looped: true,
            script: None,
            still: false,
            at: 1.0,
            seconds: 6.0,
            fps: 5.0,
            first_id: 100,
            existing: Vec::new(),
            report: Vec::new(),
        }
    }
}

pub const GUIDE_URL: &str = "https://github.com/smolvarsmyr/xmastree/blob/main/docs/home-assistant.md";

impl XmasApp {
    fn real_controllers(&self) -> Vec<(usize, std::ops::Range<usize>)> {
        self.project
            .controller_ranges()
            .into_iter()
            .filter(|(i, _)| !self.project.controllers[*i].simulated)
            .collect()
    }

    pub fn export_window(&mut self, ctx: &egui::Context) {
        let mut open = self.export.open;
        egui::Window::new("Export to Home Assistant / WLED")
            .open(&mut open)
            .default_width(460.0)
            .default_height(if self.narrow { ctx.content_rect().height() - 60.0 } else { 560.0 })
            .vscroll(true)
            .show(ctx, |ui| self.export_ui(ui));
        self.export.open = open;
    }

    fn export_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.editor_pattern();
        ui.label(
            RichText::new(
                "Tip: with the xmastree app in Home Assistant, patterns play at full speed as effects of the \
                 Xmas tree light. Send them with ☰ → Send to Home Assistant app (set up in the Tree tab).",
            )
            .color(Color32::from_rgb(140, 200, 255)),
        );
        ui.add_space(4.0);
        ui.label(RichText::new(format!("Pattern: {}", p.name)).strong());
        let e = &mut self.export;
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut e.format, ExportFormat::HaScript, "Home Assistant script");
            ui.radio_value(&mut e.format, ExportFormat::WledPresets, "WLED presets");
        });
        ui.label(
            RichText::new(match e.format {
                ExportFormat::HaScript => {
                    "A script you paste into Home Assistant. It sends the frames to WLED itself, so it suits \
                     still pictures and slow animations (a few frames per second). Needs a one-time addition \
                     to configuration.yaml, shown in the guide."
                }
                ExportFormat::WledPresets => {
                    "Presets and a playlist stored on the WLED controller. They run without Home Assistant \
                     or a computer and appear as presets/playlists in Home Assistant. Up to 10 fps and 250 presets."
                }
            })
            .weak(),
        );
        ui.hyperlink_to("Guide: using patterns in Home Assistant", GUIDE_URL);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.radio_value(&mut e.still, false, "Animation");
            ui.radio_value(&mut e.still, true, "Still picture");
        });
        egui::Grid::new("export_grid").num_columns(2).show(ui, |ui| {
            if e.still {
                ui.label("Moment");
                ui.add(egui::DragValue::new(&mut e.at).range(0.0..=600.0).speed(0.1).suffix(" s"));
                ui.end_row();
            } else {
                ui.label("Length");
                ui.add(egui::DragValue::new(&mut e.seconds).range(0.2..=120.0).speed(0.1).suffix(" s"));
                ui.end_row();
                ui.label("Frame rate");
                ui.add(egui::DragValue::new(&mut e.fps).range(0.5..=MAX_FPS).speed(0.1).suffix(" fps"));
                ui.end_row();
                if e.format == ExportFormat::HaScript {
                    ui.label("Repeat");
                    ui.checkbox(&mut e.looped, "loop until the script is stopped");
                    ui.end_row();
                }
            }
            if e.format == ExportFormat::WledPresets {
                ui.label("First preset id");
                ui.add(egui::DragValue::new(&mut e.first_id).range(1..=250));
                ui.end_row();
            }
        });
        let frames = if e.still { 1 } else { (e.seconds * e.fps).round().max(1.0) as u32 };
        if e.format == ExportFormat::WledPresets {
            let used = frames + u32::from(!e.still);
            ui.label(RichText::new(format!("Uses preset ids {}–{}.", e.first_id, e.first_id + used - 1)).weak());
        } else if !e.still {
            ui.label(RichText::new(format!("{frames} frames. Longer animations make a longer script.")).weak());
        }
        ui.add_space(6.0);

        if self.export.format == ExportFormat::HaScript {
            if self.real_controllers().is_empty() {
                ui.label(
                    RichText::new("Add your WLED controllers in the Tree tab first: the script sends to their addresses.")
                        .color(Color32::from_rgb(255, 180, 80)),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(RichText::new("⬇ Export script").strong()).clicked() {
                    self.run_script_export(true);
                }
                if ui.button("📋 Copy script").clicked() {
                    self.run_script_export(false);
                    if let Some(s) = &self.export.script {
                        ui.ctx().copy_text(s.clone());
                        self.export.report.push((true, "Copied. Paste it into a new script in YAML mode.".into()));
                    }
                }
                if ui.button("📋 Copy configuration.yaml part").clicked() {
                    ui.ctx().copy_text(ha_script::REST_COMMAND.to_string());
                }
            });
            for (ok, line) in &self.export.report {
                ui.label(RichText::new(line).color(if *ok { Color32::from_rgb(120, 210, 120) } else { Color32::from_rgb(255, 130, 100) }));
            }
            return;
        }

        let controllers = self.real_controllers();
        if controllers.is_empty() {
            ui.label(
                RichText::new("No WLED controllers are set up, so one file for the whole tree is exported.").weak(),
            );
        } else {
            ui.label("WLED's “Restore presets” replaces all presets, so read the existing ones first to keep them:");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Read presets from the controllers").clicked() {
                    self.export.existing.clear();
                    for (idx, _) in &controllers {
                        let slot: TextSlot = Arc::new(Mutex::new(None));
                        self.export.existing.push((*idx, slot.clone()));
                        crate::output::fetch_text(self.project.controllers[*idx].host.clone(), "/presets.json", slot, self.ctx.clone());
                    }
                }
            });
            for (idx, slot) in &self.export.existing {
                let name = self.project.controllers[*idx].display_name().to_string();
                let (ok, text) = match &*slot.lock().unwrap() {
                    None => (true, format!("{name}: reading…")),
                    Some(Ok(t)) => {
                        let n = serde_json::from_str::<serde_json::Value>(t)
                            .ok()
                            .and_then(|v| v.as_object().map(|o| o.values().filter(|p| p.as_object().is_some_and(|o| !o.is_empty())).count()))
                            .unwrap_or(0);
                        (true, format!("{name}: {n} existing presets will be kept"))
                    }
                    Some(Err(e)) => (false, format!("{name}: {e}")),
                };
                ui.label(RichText::new(text).color(if ok { ui.visuals().text_color() } else { Color32::from_rgb(255, 130, 100) }));
            }
        }
        ui.add_space(6.0);
        if ui.button(RichText::new("⬇ Export presets.json").strong()).clicked() {
            self.run_export();
        }
        for (ok, line) in &self.export.report {
            ui.label(RichText::new(line).color(if *ok { Color32::from_rgb(120, 210, 120) } else { Color32::from_rgb(255, 130, 100) }));
        }
    }

    fn render_export_frames(&mut self) -> Option<Vec<Vec<xmastree_core::Rgb>>> {
        let p = self.editor_pattern();
        let e = &self.export;
        let times: Vec<f64> = if e.still {
            vec![e.at as f64]
        } else {
            let n = (e.seconds * e.fps).round().max(1.0) as usize;
            (0..n).map(|k| k as f64 / e.fps as f64).collect()
        };
        // Render at the pattern's own rate so stateful patterns behave as they do live.
        match xmastree_core::script::render_frames(&self.s.code, &self.positions, p.fps, &times) {
            Ok(f) => Some(f),
            Err(err) => {
                self.export.report.push((false, format!("The pattern has an error: {err}")));
                None
            }
        }
    }

    /// Build the Home Assistant script; save it as a file when `save`.
    fn run_script_export(&mut self, save: bool) {
        self.export.report.clear();
        self.export.script = None;
        let Some(frames) = self.render_export_frames() else { return };
        let p = self.editor_pattern();
        let targets: Vec<Target> = self
            .real_controllers()
            .into_iter()
            .map(|(idx, range)| Target {
                host: self.project.controllers[idx].host.clone(),
                frames: frames.iter().map(|f| range.clone().map(|i| f.get(i).copied().unwrap_or_default()).collect()).collect(),
            })
            .collect();
        let opts = ScriptOptions {
            name: format!("Tree: {}", p.name),
            fps: self.export.fps,
            looped: self.export.looped,
        };
        match ha_script::build(&targets, &opts) {
            Ok(yaml) => {
                let kb = yaml.len() / 1000;
                if kb > 400 {
                    self.export.report.push((false, format!("The script is {kb} kB; Home Assistant's editor may be slow. Try fewer frames.")));
                }
                if save {
                    let file = format!("{}-home-assistant-script.yaml", xmastree_core::pattern::slug(&p.name));
                    self.files.save(file.clone(), yaml.clone().into_bytes());
                    self.export.report.push((true, format!("Saved {file} ({kb} kB)")));
                }
                self.export.script = Some(yaml);
            }
            Err(err) => self.export.report.push((false, err)),
        }
    }

    fn run_export(&mut self) {
        self.export.report.clear();
        let Some(frames) = self.render_export_frames() else { return };
        let p = self.editor_pattern();
        let e = &self.export;
        let opts = PresetOptions { name: p.name.clone(), first_id: e.first_id, fps: e.fps };
        let slug = xmastree_core::pattern::slug(&p.name);
        let mut targets: Vec<(String, std::ops::Range<usize>, Option<String>)> = Vec::new();
        let controllers = self.real_controllers();
        if controllers.is_empty() {
            targets.push((format!("{slug}-presets.json"), 0..self.positions.len(), None));
        }
        for (idx, range) in controllers {
            let c = &self.project.controllers[idx];
            let existing = self
                .export
                .existing
                .iter()
                .find(|(i, _)| *i == idx)
                .and_then(|(_, s)| s.lock().unwrap().clone())
                .and_then(Result::ok);
            let file = format!("{slug}-{}-presets.json", xmastree_core::pattern::slug(c.display_name()));
            targets.push((file, range, existing));
        }
        let many = targets.len() > 1;
        for (file, range, existing) in targets {
            let slices: Vec<Vec<xmastree_core::Rgb>> = frames
                .iter()
                .map(|f| range.clone().map(|i| f.get(i).copied().unwrap_or_default()).collect())
                .collect();
            match build(&slices, &opts, existing.as_deref()) {
                Ok(out) => {
                    let kept = if existing.is_some() { ", existing presets kept" } else { ", only the new presets" };
                    self.export.report.push((
                        true,
                        format!("{file}: select preset {} (“{}”){kept}", out.select_id, p.name),
                    ));
                    for w in out.warnings {
                        self.export.report.push((false, w));
                    }
                    self.files.save(file, out.json.into_bytes());
                }
                Err(err) => self.export.report.push((false, format!("{file}: {err}"))),
            }
        }
        if many {
            self.export.report.push((
                true,
                "Restore each file on its own controller, and select the preset on all of them together \
                 (a WLED sync group or one Home Assistant script)."
                    .into(),
            ));
        }
    }
}
