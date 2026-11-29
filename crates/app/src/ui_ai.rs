//! The "AI" tab: connect AI assistants through MCP (desktop) or copy a ready-made prompt.

use egui::{Color32, RichText, Ui};

use crate::app::XmasApp;

const EXAMPLES: &[&str] = &[
    "Make a slow snowfall with a few golden stars twinkling near the top of the tree.",
    "Turn my tree into a rotating candy cane spiral, then save it as 'Candy swirl'.",
    "Create fireworks that burst in red and gold, and play them on the tree.",
    "Show a countdown: fill the tree from the bottom up over 10 seconds, then flash white.",
    "Make the tree look like it's burning, but in blue and purple flames.",
];

impl XmasApp {
    pub fn ai_tab(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(860.0));
                ui.heading("Let an AI assistant program your lights");
                ui.label(
                    "xmastree includes an MCP (Model Context Protocol) server. Connected assistants such as Claude can \
                     read your tree's layout, write patterns, look at rendered previews of them, and play them on the \
                     tree — you see them appear here live.",
                );
                ui.add_space(8.0);
                #[cfg(not(target_arch = "wasm32"))]
                self.mcp_native_ui(ui);
                #[cfg(target_arch = "wasm32")]
                {
                    ui.label(
                        RichText::new(
                            "The MCP connector runs in the desktop app (or `xmastree-cli mcp` on a Raspberry Pi), \
                             because a web page cannot be launched by an AI client. In the browser you can copy a \
                             prompt with the full pattern guide and your tree's size into any AI chat, then paste the \
                             code it writes into the editor.",
                        )
                        .color(Color32::from_rgb(255, 210, 120)),
                    );
                }
                ui.add_space(10.0);
                ui.heading("Without MCP: copy a prompt");
                ui.label("Paste this into any AI chat, add what you want to see, and paste the resulting code into the ✨ Patterns editor.");
                if ui.button("📋 Copy prompt with the pattern guide").clicked() {
                    let b = self.project.bounds();
                    let prompt = format!(
                        "I have a Christmas tree with {} addressable LEDs whose 3D positions are known (GIFT coordinates: \
                         z up from 0 to {:.2}, trunk at x = y = 0, x/y within about -1..1). Write a light pattern for it in \
                         the Rhai language using the API below. Reply with one complete code block.\n\nWhat I want: \n\n---\n{}",
                        self.positions.len(),
                        b.max[2],
                        xmastree_core::pattern::GUIDE
                    );
                    ui.ctx().copy_text(prompt);
                    self.toast("Prompt copied to the clipboard");
                }
                ui.add_space(10.0);
                ui.heading("Ideas to try");
                for e in EXAMPLES {
                    ui.horizontal(|ui| {
                        ui.label(format!("“{e}”"));
                        if ui.small_button("📋").on_hover_text("Copy").clicked() {
                            ui.ctx().copy_text(e.to_string());
                        }
                    });
                }
                ui.add_space(10.0);
                if ui.button("📖 Open the pattern guide").clicked() {
                    self.show_guide = true;
                }
            });
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn mcp_native_ui(&mut self, ui: &mut Ui) {
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "xmastree".into());
        ui.horizontal(|ui| {
            let mut on = self.mcp.is_some();
            if ui.checkbox(&mut on, "MCP server").changed() {
                self.s.mcp_enabled = on;
                if on {
                    self.start_mcp();
                } else {
                    self.mcp = None;
                }
            }
            match (&self.mcp, &self.mcp_error) {
                (Some(m), _) => {
                    ui.label(RichText::new(format!("running at {}", m.url())).color(Color32::from_rgb(120, 210, 120)));
                }
                (None, Some(e)) => {
                    ui.label(RichText::new(e).color(Color32::from_rgb(255, 120, 100)));
                }
                _ => {
                    ui.label(RichText::new("off").weak());
                }
            }
        });
        ui.checkbox(&mut self.s.ai_may_light, "Let the AI switch on sending to the real lights");
        ui.add_space(8.0);

        let json = format!(
            "{{\n  \"mcpServers\": {{\n    \"xmastree\": {{\n      \"command\": {},\n      \"args\": [\"mcp\"]\n    }}\n  }}\n}}",
            serde_json::to_string(&exe).unwrap_or_default()
        );
        let url = self.mcp.as_ref().map_or("http://127.0.0.1:7878/mcp".to_string(), |m| m.url());
        egui::CollapsingHeader::new("Claude Desktop").default_open(true).show(ui, |ui| {
            ui.label("Settings > Developer > Edit Config, add this to claude_desktop_config.json and restart Claude:");
            code_block(ui, &json);
            ui.label(
                RichText::new(
                    "Claude starts `xmastree mcp`, which hands every request to this window while it is open \
                     and drives the lights directly when it is not.",
                )
                .weak(),
            );
        });
        egui::CollapsingHeader::new("Claude Code").default_open(true).show(ui, |ui| {
            code_block(ui, &format!("claude mcp add xmastree -- {} mcp", shell_quote(&exe)));
            ui.label(RichText::new("or connect straight to this window over HTTP:").weak());
            code_block(ui, &format!("claude mcp add --transport http xmastree {url}"));
        });
        egui::CollapsingHeader::new("Other MCP clients (VS Code, Cursor, …)").show(ui, |ui| {
            ui.label("Streamable HTTP endpoint (this machine only):");
            code_block(ui, &url);
            ui.label("or the stdio command:");
            code_block(ui, &format!("{} mcp", shell_quote(&exe)));
        });
        if let Some(m) = &self.mcp {
            let log = m.log.lock().unwrap().clone();
            if !log.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("Recent AI activity").strong());
                for l in log.iter().rev().take(12) {
                    ui.label(RichText::new(l).monospace().small());
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-:\\".contains(c)) {
        s.to_string()
    } else {
        format!("\"{s}\"")
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn code_block(ui: &mut Ui, text: &str) {
    ui.horizontal_top(|ui| {
        if ui.small_button("📋").on_hover_text("Copy").clicked() {
            ui.ctx().copy_text(text.to_string());
        }
        egui::Frame::group(ui.style()).show(ui, |ui| {
            // Long paths and commands wrap instead of running off narrow screens.
            ui.add(egui::Label::new(RichText::new(text).monospace()).wrap_mode(egui::TextWrapMode::Wrap));
        });
    });
}
