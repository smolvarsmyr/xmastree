//! What the MCP tools act on. The desktop app implements [`Host`] so that AI requests show
//! up live in its visualizer; [`HeadlessHost`] drives the lights directly from this process
//! (for Claude Desktop without the app open, or a Raspberry Pi next to the tree).

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::{Value, json};
use xmastree_core::library::{Library, default_project_path, load_project};
use xmastree_core::player::{PlaySource, Player};
use xmastree_core::{Pattern, Project, Rgb};

pub trait Host: Send + Sync + 'static {
    /// Short description used in status messages, e.g. "desktop app".
    fn kind(&self) -> &'static str;
    /// The current tree (controllers and LED positions).
    fn project(&self) -> Project;
    fn library(&self) -> Library;
    /// Compile and start a pattern on the lights (and in the app's 3D view, if any).
    fn play_pattern(&self, pattern: Pattern) -> Result<String, String>;
    /// Show fixed colours.
    fn show_colors(&self, name: String, colors: Vec<Rgb>) -> Result<String, String>;
    /// Stop playback. `release` hands the lights back to WLED's own effects.
    fn stop(&self, release: bool) -> Result<String, String>;
    fn set_brightness(&self, brightness: f32) -> Result<String, String>;
    fn status(&self) -> Value;
    /// Called after a pattern was written to the library.
    fn pattern_saved(&self, _pattern: &Pattern) {}
}

/// Plays to the lights from this process.
pub struct HeadlessHost {
    project_path: PathBuf,
    library: Library,
    state: Mutex<HeadlessState>,
}

struct HeadlessState {
    project: Project,
    loaded_at: Option<SystemTime>,
    player: Option<Player>,
    brightness: f32,
    load_error: Option<String>,
}

impl HeadlessHost {
    /// Use the tree file at `path` (default: the file the desktop app saves to).
    pub fn new(path: Option<PathBuf>, library: Option<Library>) -> Self {
        let host = Self {
            project_path: path.unwrap_or_else(default_project_path),
            library: library.unwrap_or_default(),
            state: Mutex::new(HeadlessState {
                project: Project::default(),
                loaded_at: None,
                player: None,
                brightness: 1.0,
                load_error: None,
            }),
        };
        host.refresh();
        host
    }

    /// Reload the tree file if it changed on disk (e.g. the user edited it in the app).
    fn refresh(&self) {
        let mut st = self.state.lock().unwrap();
        let modified = std::fs::metadata(&self.project_path).and_then(|m| m.modified()).ok();
        if modified.is_some() && modified == st.loaded_at {
            return;
        }
        match load_project(&self.project_path) {
            Ok(p) => {
                st.project = p;
                st.load_error = None;
                st.loaded_at = modified;
                if let Some(player) = &st.player {
                    player.set_project(st.project.clone());
                }
            }
            Err(e) => {
                if modified.is_none() {
                    st.load_error = Some(format!(
                        "No tree file at {} yet. Open the xmastree app to set up controllers and scan the tree; \
                         until then a placeholder cone of LEDs is used.",
                        self.project_path.display()
                    ));
                    if st.project.controllers.is_empty() && st.project.leds.is_empty() {
                        st.project = Project::matt_parker_2021();
                        st.project.name = "Placeholder (Matt Parker's 2021 tree)".into();
                    }
                } else {
                    st.load_error = Some(e);
                }
                st.loaded_at = modified;
            }
        }
    }

    fn with_player<R>(&self, f: impl FnOnce(&Player) -> R) -> R {
        self.refresh();
        let mut st = self.state.lock().unwrap();
        if st.player.is_none() {
            let player = Player::spawn(st.project.clone(), None);
            player.set_brightness(st.brightness);
            st.player = Some(player);
        }
        f(st.player.as_ref().unwrap())
    }

    /// Stop local playback (used when requests are forwarded to the desktop app instead).
    pub fn stop_local(&self) {
        let mut st = self.state.lock().unwrap();
        if let Some(p) = st.player.take() {
            p.stop(true);
        }
    }

    fn controllers_note(&self) -> String {
        let st = self.state.lock().unwrap();
        if st.project.controller_led_count() == 0 {
            " (no WLED controllers are configured yet, so nothing is visible on a real tree)".into()
        } else {
            String::new()
        }
    }
}

impl Host for HeadlessHost {
    fn kind(&self) -> &'static str {
        "headless server"
    }

    fn project(&self) -> Project {
        self.refresh();
        self.state.lock().unwrap().project.clone()
    }

    fn library(&self) -> Library {
        self.library.clone()
    }

    fn play_pattern(&self, pattern: Pattern) -> Result<String, String> {
        let name = pattern.name.clone();
        self.with_player(|p| p.play(PlaySource::Pattern(pattern)))?;
        Ok(format!("Playing '{name}' on the lights{}.", self.controllers_note()))
    }

    fn show_colors(&self, name: String, colors: Vec<Rgb>) -> Result<String, String> {
        self.with_player(|p| p.play(PlaySource::Solid { name, colors }))?;
        Ok(format!("Colours set{}.", self.controllers_note()))
    }

    fn stop(&self, release: bool) -> Result<String, String> {
        self.with_player(|p| p.stop(release));
        Ok(if release {
            "Stopped; WLED is back in control of its own effects.".into()
        } else {
            "Stopped; the lights are off.".into()
        })
    }

    fn set_brightness(&self, brightness: f32) -> Result<String, String> {
        let b = brightness.clamp(0.0, 1.0);
        self.state.lock().unwrap().brightness = b;
        self.with_player(|p| p.set_brightness(b));
        Ok(format!("Output brightness set to {:.0}%.", b * 100.0))
    }

    fn status(&self) -> Value {
        self.refresh();
        let st = self.state.lock().unwrap();
        let player = st.player.as_ref().map(|p| p.status());
        json!({
            "host": self.kind(),
            "tree_file": self.project_path.display().to_string(),
            "tree_file_problem": st.load_error,
            "playing": player.as_ref().and_then(|p| p.playing.clone()),
            "player": player,
            "brightness": st.brightness,
        })
    }
}
