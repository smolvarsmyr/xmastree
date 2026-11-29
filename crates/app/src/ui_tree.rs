//! The "Tree" tab: light controllers, LED positions and quick light tests.

use std::sync::{Arc, Mutex};

use egui::{Color32, RichText, Ui};
use xmastree_core::{Controller, Project, Protocol, Rgb};

use crate::app::{Tab, XmasApp};
use crate::files::Purpose;
use crate::viewer::Overlay;

enum Action {
    Up(usize),
    Down(usize),
    Remove(usize),
    Test(usize),
    Identify(usize),
    UseCount(usize, usize),
}

impl XmasApp {
    pub fn tree_tab(&mut self, ui: &mut Ui) {
        if !self.narrow {
            egui::Panel::right("tree_view").resizable(true).default_size(380.0).show(ui, |ui| {
                let marked = self.project.uncertain.clone();
                let caption = if self.project.has_positions() {
                    format!("{} LEDs — orange rings: estimated positions", self.positions.len())
                } else {
                    "Not scanned yet: placeholder cone".to_string()
                };
                let colors = self.playback.colors.clone();
                self.s.viewer.show(ui, &self.positions, &colors, &Overlay { marked: &marked, caption: Some(caption), ..Default::default() });
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(900.0));
                if !self.s.welcome_done {
                    self.welcome(ui);
                }
                self.controllers_ui(ui);
                ui.add_space(14.0);
                self.positions_ui(ui);
                ui.add_space(14.0);
                self.light_test_ui(ui);
                ui.add_space(14.0);
                self.ha_app_ui(ui);
            });
        });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        egui::Frame::group(ui.style()).fill(ui.visuals().faint_bg_color).show(ui, |ui| {
            ui.label(RichText::new("Welcome! 🎄").strong().size(18.0));
            ui.label(
                "1. Add your WLED controller(s) below — one per light strip, in wiring order.\n\
                 2. Scan the tree in the 📷 Scan tab with a webcam or phone camera to measure where every LED is.\n\
                 3. Play and write patterns in the ✨ Patterns tab, or let an AI assistant design them (💬 AI tab).\n\
                 No hardware yet? Add a simulated tree and try the whole flow.",
            );
            ui.horizontal(|ui| {
                if ui.button("Add a simulated tree (demo)").clicked() {
                    self.project.controllers.push(Controller::simulated(300));
                    self.project.leds.clear();
                    self.project.uncertain.clear();
                    self.project.scan = None;
                    self.project.name = "Demo tree".into();
                    self.s.welcome_done = true;
                    self.toast("Added a simulated 300-LED tree. Next: open the 📷 Scan tab.");
                }
                if ui.button("Got it").clicked() {
                    self.s.welcome_done = true;
                }
            });
        });
        ui.add_space(10.0);
    }

    fn controllers_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Light controllers");
            ui.label(RichText::new(format!("{} LEDs in total", self.project.controller_led_count())).weak());
        });
        ui.label(
            RichText::new("LEDs are numbered across controllers in this order: the first controller's LEDs come first.")
                .weak(),
        );
        ui.add_space(4.0);
        let mut actions = Vec::new();
        let ranges = self.project.controller_ranges();
        let count = self.project.controllers.len();
        for (i, c) in self.project.controllers.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut c.enabled, "").on_hover_text("Enabled");
                    ui.add(egui::TextEdit::singleline(&mut c.name).hint_text("Name").desired_width(130.0));
                    if c.simulated {
                        ui.label(RichText::new("simulated tree").italics());
                    } else {
                        ui.label("Host");
                        ui.add(egui::TextEdit::singleline(&mut c.host).hint_text("192.168.1.50 or wled.local").desired_width(170.0));
                    }
                    ui.label("LEDs");
                    ui.add(egui::DragValue::new(&mut c.led_count).range(1..=20_000).speed(1.0));
                    if !c.simulated {
                        egui::ComboBox::from_id_salt(("proto", i)).selected_text(c.protocol.label()).show_ui(ui, |ui| {
                            for p in Protocol::ALL {
                                ui.selectable_value(&mut c.protocol, p, p.label());
                            }
                        });
                        if ui.button("Test").on_hover_text("Ask the controller for its version and LED count").clicked() {
                            actions.push(Action::Test(i));
                        }
                        if ui.button("Blink").on_hover_text("Make this controller's LEDs blink").clicked() {
                            actions.push(Action::Identify(i));
                        }
                    }
                    if i > 0 && ui.small_button("⬆").on_hover_text("Move up").clicked() {
                        actions.push(Action::Up(i));
                    }
                    if i + 1 < count && ui.small_button("⬇").on_hover_text("Move down").clicked() {
                        actions.push(Action::Down(i));
                    }
                    if ui.small_button("🗑").on_hover_text("Remove").clicked() {
                        actions.push(Action::Remove(i));
                    }
                });
                if let Some((_, r)) = ranges.iter().find(|(idx, _)| *idx == i) {
                    ui.label(RichText::new(format!("Global LEDs {}–{}", r.start, r.end.saturating_sub(1))).weak().small());
                }
                match self.info_results.get(&i) {
                    Some(Ok(info)) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("✔ {}", info.summary())).color(Color32::from_rgb(120, 210, 120)));
                            if info.leds.count > 0 && info.leds.count != c.led_count && ui.button(format!("Use {} LEDs", info.leds.count)).clicked() {
                                actions.push(Action::UseCount(i, info.leds.count));
                            }
                        });
                        if info.leds.rgbw {
                            ui.label(RichText::new("This strip is RGBW; xmastree sends RGB (white channel off).").weak());
                        }
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("✖ {e}")).color(Color32::from_rgb(255, 120, 100)));
                    }
                    None => {
                        if self.info_slots.iter().any(|(k, _)| *k == i) {
                            ui.label(RichText::new("Contacting…").weak());
                        }
                    }
                }
            });
        }
        for a in actions {
            match a {
                Action::Up(i) => self.project.controllers.swap(i, i - 1),
                Action::Down(i) => self.project.controllers.swap(i, i + 1),
                Action::Remove(i) => {
                    self.project.controllers.remove(i);
                    self.info_results.clear();
                }
                Action::Test(i) => {
                    let slot = Arc::new(Mutex::new(None));
                    self.info_results.remove(&i);
                    self.info_slots.push((i, slot.clone()));
                    crate::output::fetch_info(self.project.controllers[i].host.clone(), slot, self.ctx.clone());
                }
                Action::Identify(i) => {
                    crate::output::post_state(self.project.controllers[i].host.clone(), xmastree_core::wled::json_identify());
                    self.toast("Sent blink — pick an effect in WLED or press 'Hand back to WLED' to stop it");
                }
                Action::UseCount(i, n) => self.project.controllers[i].led_count = n,
            }
        }
        ui.horizontal_wrapped(|ui| {
            #[cfg(not(target_arch = "wasm32"))]
            if ui
                .add_enabled(!self.discovering, egui::Button::new("🔍 Find WLED on the network"))
                .on_hover_text("Search for WLED controllers with mDNS")
                .clicked()
            {
                self.discovering = true;
                let slot = self.discovery.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let r = xmastree_core::net::discover_wled(std::time::Duration::from_secs(3));
                    *slot.lock().unwrap() = Some(r);
                    ctx.request_repaint();
                });
            }
            if ui.button("➕ Add WLED controller").clicked() {
                let n = self.project.controllers.len() + 1;
                self.project.controllers.push(Controller::new(format!("Strip {n}"), "", 100));
            }
            if ui.button("➕ Add simulated tree").on_hover_text("A virtual tree you can scan with the simulated camera").clicked() {
                self.project.controllers.push(Controller::simulated(300));
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.discovery_results(ui);
        #[cfg(target_arch = "wasm32")]
        ui.label(
            RichText::new(
                "In the browser LEDs are sent with WLED's JSON API (or WebSocket DDP on recent firmware). \
                 If this page is https://, use the controller's IP address or .local name; Chrome will ask \
                 for permission to access the local network.",
            )
            .weak(),
        );
        #[cfg(not(target_arch = "wasm32"))]
        ui.label(RichText::new("Auto uses DDP over UDP (port 4048): smooth realtime streaming to WLED.").weak());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn discovery_results(&mut self, ui: &mut Ui) {
        if self.discovering {
            let done = self.discovery.lock().unwrap().is_some();
            if done {
                self.discovering = false;
            } else {
                ui.label(RichText::new("Searching for WLED controllers…").weak());
                return;
            }
        }
        let result = self.discovery.lock().unwrap().clone();
        match result {
            Some(Ok(list)) if list.is_empty() => {
                ui.label(RichText::new("No WLED controllers answered. Enter the IP address shown in the WLED app instead.").weak());
            }
            Some(Ok(list)) => {
                for d in list {
                    let known = self.project.controllers.iter().any(|c| xmastree_core::wled::host_without_port(&c.host) == d.host);
                    ui.horizontal(|ui| {
                        ui.label(format!("{} ({})", d.name, d.host));
                        if known {
                            ui.label(RichText::new("added").weak());
                        } else if ui.small_button("➕ Add").clicked() {
                            let mut c = Controller::new(d.name.clone(), d.host.clone(), 100);
                            c.enabled = true;
                            self.project.controllers.push(c);
                            // Ask it for its LED count right away.
                            let i = self.project.controllers.len() - 1;
                            let slot = Arc::new(Mutex::new(None));
                            self.info_slots.push((i, slot.clone()));
                            crate::output::fetch_info(d.host.clone(), slot, self.ctx.clone());
                        }
                    });
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(Color32::from_rgb(255, 120, 100)));
            }
            None => {}
        }
    }

    fn positions_ui(&mut self, ui: &mut Ui) {
        ui.heading("LED positions");
        ui.horizontal(|ui| {
            ui.label("Tree name");
            ui.text_edit_singleline(&mut self.project.name);
        });
        let n = self.project.leds.len();
        if n > 0 {
            let mut text = format!("{n} LEDs have 3D positions");
            if !self.project.uncertain.is_empty() {
                text.push_str(&format!(", {} of them estimated", self.project.uncertain.len()));
            }
            ui.label(text);
        } else {
            ui.label("Not scanned yet. Patterns use a placeholder cone until you scan the tree or import coordinates.");
        }
        let c = self.project.controller_led_count();
        if n > 0 && c > 0 && n != c {
            ui.label(
                RichText::new(format!(
                    "⚠ The positions are for {n} LEDs but the controllers drive {c}. Scan the tree or import matching coordinates."
                ))
                .color(Color32::from_rgb(255, 180, 80)),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("📂 Open tree…").on_hover_text("A .yaml tree file or a GIFT coordinates .csv").clicked() {
                self.files.open(Purpose::Tree, &self.ctx);
            }
            if ui.button("💾 Save tree…").clicked() {
                let name = format!("{}.tree.yaml", xmastree_core::pattern::slug(&self.project.name));
                self.files.save(name, self.project.to_yaml().into_bytes());
            }
            if ui
                .add_enabled(n > 0, egui::Button::new("📤 Export GIFT CSV…"))
                .on_hover_text("x,y,z per line, compatible with Matt Parker's tree tools")
                .clicked()
            {
                let name = format!("{}-coords.csv", xmastree_core::pattern::slug(&self.project.name));
                self.files.save(name, self.project.coords_csv().into_bytes());
            }
            if ui.button("🎄 Matt Parker's 2021 tree").on_hover_text("Load the example coordinates (500 LEDs)").clicked() {
                let p = Project::matt_parker_2021();
                self.project.leds = p.leds;
                self.project.uncertain.clear();
                self.toast("Loaded Matt Parker's 2021 coordinates");
            }
            if ui.add_enabled(n > 0, egui::Button::new("🗑 Clear positions")).clicked() {
                self.project.leds.clear();
                self.project.uncertain.clear();
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        ui.label(
            RichText::new(format!(
                "Saved automatically to {} (the MCP server reads it from there).",
                xmastree_core::library::default_project_path().display()
            ))
            .weak()
            .small(),
        );
        if ui.link("📷 Scan the tree with a camera").clicked() {
            self.s.tab = Tab::Scan;
        }
    }

    fn ha_app_ui(&mut self, ui: &mut Ui) {
        ui.heading("Home Assistant app");
        ui.label(
            RichText::new(
                "With the xmastree app installed in Home Assistant, your tree plays patterns at full speed with no \
                 computer on, as the \u{201c}Xmas tree\u{201d} light (its effects are your patterns). Send it your tree and patterns here.",
            )
            .weak(),
        );
        ui.hyperlink_to("How to install the app", "https://github.com/smolvarsmyr/xmastree/blob/main/ha-app/DOCS.md");
        egui::Grid::new("ha_app").num_columns(2).show(ui, |ui| {
            ui.label("Address");
            ui.add(egui::TextEdit::singleline(&mut self.s.ha_app_url).hint_text("http://homeassistant.local:8099").desired_width(260.0));
            ui.end_row();
            ui.label("Access token");
            ui.add(egui::TextEdit::singleline(&mut self.s.ha_app_token).password(true).hint_text("only if set in the app").desired_width(260.0));
            ui.end_row();
        });
        let busy = self.ha_pending.is_some();
        ui.label("The app needs your tree (WLED controllers and LED positions) before it can light anything. Send it again whenever you change controllers or rescan.");
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Check connection")).clicked() {
                self.send_to_ha_app("check", vec![("GET", "/api/info".into(), None)]);
            }
            let real = self.has_real_controllers();
            let mine = self.user_patterns();
            let label = match mine.len() {
                0 => "⬆ Send tree".to_string(),
                1 => "⬆ Send tree and 1 pattern".to_string(),
                n => format!("⬆ Send tree and {n} patterns"),
            };
            if ui
                .add_enabled(!busy && real, egui::Button::new(RichText::new(label).strong()))
                .on_hover_text("Sends your WLED controllers, the scanned LED positions and the patterns you saved")
                .on_disabled_hover_text("Add your WLED controllers above first")
                .clicked()
            {
                let mut reqs = vec![("PUT", "/api/tree".to_string(), Some(self.project.to_yaml()))];
                reqs.extend(mine.iter().map(|p| ("PUT", "/api/patterns".to_string(), Some(p.to_source()))));
                let what = match mine.len() {
                    0 => "Sent the tree to the Home Assistant app".to_string(),
                    n => format!("Sent the tree and {n} pattern{} to the Home Assistant app", if n == 1 { "" } else { "s" }),
                };
                self.send_to_ha_app(&what, reqs);
            }
        });
        if busy {
            ui.label(RichText::new("Talking to the app…").weak());
        } else if let Some((ok, msg)) = &self.ha_result {
            ui.label(RichText::new(msg).color(if *ok { Color32::from_rgb(120, 210, 120) } else { Color32::from_rgb(255, 130, 100) }));
        }
    }

    fn light_test_ui(&mut self, ui: &mut Ui) {
        ui.heading("Test the lights");
        ui.horizontal_wrapped(|ui| {
            if ui.button("⬜ All white").clicked() {
                self.show_static("All white", Rgb::new(255, 255, 255));
            }
            if ui.button("🔴 All red").clicked() {
                self.show_static("All red", Rgb::new(255, 0, 0));
            }
            if ui.button("All green").clicked() {
                self.show_static("All green", Rgb::new(0, 255, 0));
            }
            if ui.button("⬛ All off").clicked() {
                self.show_static("All off", Rgb::BLACK);
            }
            if ui.button("↩ Hand back to WLED").on_hover_text("Stop sending; WLED resumes its own effects").clicked() {
                self.s.live_output = false;
                self.playback.playing = false;
                self.output.release();
                self.toast("WLED is running its own effects again");
            }
        });
        ui.horizontal(|ui| {
            ui.label("Light a single LED:");
            let mut idx = self.scan.selected_led.unwrap_or(0);
            let max = self.project.controller_led_count().max(self.positions.len()).max(1) - 1;
            ui.add(egui::DragValue::new(&mut idx).range(0..=max));
            self.scan.selected_led = Some(idx);
            if ui.button("Show").clicked() {
                let n = max + 1;
                let mut colors = vec![Rgb::BLACK; n];
                colors[idx] = Rgb::WHITE;
                self.playback.set_static(format!("LED {idx}"), colors);
                self.s.live_output = true;
                let c = self.playback.colors.clone();
                self.output.send(&c);
            }
        });
        let status = self.output.status();
        if !status.is_empty() {
            ui.add_space(4.0);
            for s in status {
                let (text, color) = match &s.error {
                    Some(e) => (format!("{} ({}): {e}", s.name, s.protocol), Color32::from_rgb(255, 140, 110)),
                    None => (format!("{} ({}): {} frames sent", s.name, s.protocol, s.frames), ui.visuals().weak_text_color()),
                };
                ui.label(RichText::new(text).color(color).small());
            }
        }
    }
}
