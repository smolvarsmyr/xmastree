//! Application state, persistence and the per-frame logic shared by all tabs.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use egui::{Color32, RichText, Ui};
use serde::{Deserialize, Serialize};
use xmastree_core::calib::reconstruct::SolveResult;
use xmastree_core::calib::scan::{ScanSettings, Scanner};
use xmastree_core::calib::sim::{VirtualTree, synthetic_tree};
use xmastree_core::pattern::builtin_patterns;
use xmastree_core::{FrameAnimation, Pattern, Project, Rgb, ScriptError};

use crate::camera::{CameraChoice, CameraSource};
use crate::files::{Files, LoadedFile, Purpose, classify};
use crate::output::{InfoSlot, Output, SimLights};
use crate::playback::Playback;
use crate::viewer::Viewer;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    Tree,
    Scan,
    #[default]
    Patterns,
    Ai,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PerspectiveMode {
    Auto,
    Off,
    Manual,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SolveUi {
    pub perspective: PerspectiveMode,
    /// Camera distance ÷ tree height for manual perspective.
    pub ratio: f32,
    pub fix_gaps: bool,
    pub gap_factor: f32,
    pub outlier_sigma: f32,
}

impl Default for SolveUi {
    fn default() -> Self {
        Self {
            perspective: PerspectiveMode::Auto,
            ratio: 1.8,
            fix_gaps: true,
            gap_factor: 2.5,
            outlier_sigma: 3.5,
        }
    }
}

/// Everything persisted between sessions (eframe storage: a file on desktop,
/// localStorage in the browser).
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub tab: Tab,
    pub live_output: bool,
    pub brightness: f32,
    pub viewer: Viewer,
    pub scan: ScanSettings,
    pub solve: SolveUi,
    pub camera: CameraChoice,
    pub network_camera_url: String,
    pub code: String,
    pub live_coding: bool,
    pub mcp_enabled: bool,
    pub ai_may_light: bool,
    /// Browser only: the tree and saved patterns (desktop uses files).
    pub project: Option<Project>,
    pub user_patterns: Vec<Pattern>,
    pub csv_fps: f32,
    pub narrow_view: NarrowView,
    pub welcome_done: bool,
    /// Address of the xmastree Home Assistant app.
    pub ha_app_url: String,
    pub ha_app_token: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NarrowView {
    #[default]
    Code,
    Library,
    Player,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tab: Tab::Patterns,
            live_output: false,
            brightness: 0.8,
            viewer: Viewer::default(),
            scan: ScanSettings::default(),
            solve: SolveUi::default(),
            camera: CameraChoice::default(),
            network_camera_url: "http://192.168.1.20:8080/shot.jpg".into(),
            code: builtin_patterns().into_iter().next().map(|p| p.to_source()).unwrap_or_default(),
            live_coding: true,
            mcp_enabled: true,
            ai_may_light: true,
            project: None,
            user_patterns: Vec::new(),
            csv_fps: 30.0,
            narrow_view: NarrowView::Code,
            welcome_done: false,
            ha_app_url: "http://homeassistant.local:8099".into(),
            ha_app_token: String::new(),
        }
    }
}

pub type Job = Box<dyn FnOnce(&mut XmasApp) + Send>;

pub struct Toast {
    pub text: String,
    pub until: f64,
    pub error: bool,
}

#[derive(Default)]
pub struct EditorState {
    pub error: Option<ScriptError>,
    pub last_edit: Option<f64>,
    pub show_log: bool,
}

pub struct ScanState {
    pub camera: Option<Box<dyn CameraSource>>,
    pub scanner: Option<Scanner>,
    /// Index into `project.scan.views` being scanned.
    pub view_index: Option<usize>,
    pub texture: Option<egui::TextureHandle>,
    pub frame_size: [usize; 2],
    pub last_texture_update: f64,
    pub show_diff: bool,
    pub pending_gen: Option<u64>,
    pub result: Option<SolveResult>,
    pub solve_error: Option<String>,
    pub selected_led: Option<usize>,
    pub new_view_angle: f32,
    pub devices: Vec<(String, String)>,
    pub last_progress: usize,
    /// When the last light command was sent, while waiting for it to be applied.
    pub pending_since: f64,
}

impl Default for ScanState {
    fn default() -> Self {
        Self {
            camera: None,
            scanner: None,
            view_index: None,
            texture: None,
            frame_size: [0, 0],
            last_texture_update: 0.0,
            show_diff: false,
            pending_gen: None,
            result: None,
            solve_error: None,
            selected_led: None,
            new_view_angle: 0.0,
            devices: Vec::new(),
            last_progress: 0,
            pending_since: 0.0,
        }
    }
}

pub struct XmasApp {
    pub s: Settings,
    pub project: Project,
    applied_project: Project,
    pub positions: Vec<[f32; 3]>,
    pub clock: web_time::Instant,
    pub now: f64,
    pub sim: SimLights,
    pub sim_tree: Rc<VirtualTree>,
    pub output: Output,
    pub playback: Playback,
    pub files: Files,
    pub toasts: Vec<Toast>,
    pub library: Vec<Pattern>,
    pub editor: EditorState,
    pub scan: ScanState,
    pub info_slots: Vec<(usize, InfoSlot)>,
    pub info_results: std::collections::HashMap<usize, Result<xmastree_core::wled::WledInfo, String>>,
    /// Desktop: result of the last network search for WLED controllers.
    #[cfg(not(target_arch = "wasm32"))]
    pub discovery: Arc<Mutex<Option<Result<Vec<xmastree_core::net::Discovered>, String>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub discovering: bool,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
    save_due: Option<f64>,
    pub narrow: bool,
    touch_style_on: bool,
    pub show_guide: bool,
    pub export: crate::ui_export::ExportState,
    /// A request to the Home Assistant app in flight: what it was, and where the answer lands.
    pub ha_pending: Option<(String, crate::output::TextSlot)>,
    /// Last result from the Home Assistant app (ok, message).
    pub ha_result: Option<(bool, String)>,
    pub ctx: egui::Context,
    #[cfg(not(target_arch = "wasm32"))]
    pub mcp: Option<crate::mcp_host::McpRuntime>,
    #[cfg(not(target_arch = "wasm32"))]
    pub mcp_snapshot: Arc<Mutex<Project>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub mcp_error: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub tour: Option<crate::tour::Tour>,
}

/// Browser storage for the things that must survive updates. They live under their own
/// keys (not inside the general settings) and are written soon after every change, because
/// phones often close the page without giving the app a chance to save.
#[cfg(target_arch = "wasm32")]
mod web_store {
    pub const TREE: &str = "xmastree.tree.yaml";
    pub const PATTERNS: &str = "xmastree.patterns.json";

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    pub fn get(key: &str) -> Option<String> {
        storage()?.get_item(key).ok()?
    }

    pub fn set(key: &str, value: &str) -> Result<(), String> {
        storage()
            .ok_or("browser storage is unavailable")?
            .set_item(key, value)
            .map_err(|_| "browser storage is full or blocked".to_string())
    }
}

fn initial_project(stored: Option<Project>) -> Project {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = stored;
        let path = xmastree_core::library::default_project_path();
        if path.exists() {
            match xmastree_core::library::load_project(&path) {
                Ok(p) => return p,
                Err(e) => log::error!("{e}"),
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(p) = web_store::get(web_store::TREE).and_then(|t| Project::from_yaml(&t).ok()) {
            return p;
        }
        // Older versions kept the tree inside the settings.
        if let Some(p) = stored {
            return p;
        }
    }
    let mut p = Project::matt_parker_2021();
    p.name = "Matt Parker's 2021 tree (example)".into();
    p
}

impl XmasApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut s: Settings = cc
            .storage
            .and_then(|st| eframe::get_value(st, eframe::APP_KEY))
            .unwrap_or_default();
        let project = initial_project(s.project.take());
        #[cfg(target_arch = "wasm32")]
        if let Some(list) = web_store::get(web_store::PATTERNS).and_then(|t| serde_json::from_str::<Vec<Pattern>>(&t).ok()) {
            s.user_patterns = list;
        }
        let sim: SimLights = Arc::new(Mutex::new(Vec::new()));
        let mut output = Output::new(&project, sim.clone());
        output.set_brightness(s.brightness);
        let (jobs_tx, jobs_rx) = channel();
        let positions = project.positions();
        let sim_tree = Rc::new(make_sim_tree(&project));
        let mut app = Self {
            applied_project: project.clone(),
            positions,
            project,
            clock: web_time::Instant::now(),
            now: 0.0,
            sim,
            sim_tree,
            output,
            playback: Playback::default(),
            files: Files::default(),
            toasts: Vec::new(),
            library: Vec::new(),
            editor: EditorState::default(),
            scan: ScanState::default(),
            info_slots: Vec::new(),
            info_results: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            discovery: Arc::new(Mutex::new(None)),
            #[cfg(not(target_arch = "wasm32"))]
            discovering: false,
            jobs_tx,
            jobs_rx,
            save_due: None,
            narrow: false,
            touch_style_on: false,
            show_guide: false,
            export: Default::default(),
            ha_pending: None,
            ha_result: None,
            ctx: cc.egui_ctx.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            mcp: None,
            #[cfg(not(target_arch = "wasm32"))]
            mcp_snapshot: Arc::new(Mutex::new(Project::default())),
            #[cfg(not(target_arch = "wasm32"))]
            mcp_error: None,
            #[cfg(not(target_arch = "wasm32"))]
            tour: crate::tour::Tour::from_env(),
            s,
        };
        #[cfg(target_arch = "wasm32")]
        {
            // Move a tree loaded from older storage into its own key straight away.
            app.save_due = Some(1.0);
        }
        app.reload_library();
        app.run_editor();
        #[cfg(not(target_arch = "wasm32"))]
        {
            *app.mcp_snapshot.lock().unwrap() = app.project.clone();
            if app.s.mcp_enabled {
                app.start_mcp();
            }
        }
        app
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), until: self.now + 4.0, error: false });
    }

    pub fn toast_error(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), until: self.now + 7.0, error: true });
    }

    // ---- Patterns -------------------------------------------------------------------------

    pub fn reload_library(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.library = xmastree_core::library::Library::default().all();
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut v = self.s.user_patterns.clone();
            v.extend(builtin_patterns());
            self.library = v;
        }
    }

    /// The pattern currently in the editor.
    pub fn editor_pattern(&self) -> Pattern {
        Pattern::from_source(&self.s.code, "Untitled")
    }

    /// Compile the editor contents and play them.
    pub fn run_editor(&mut self) {
        let pattern = self.editor_pattern();
        match self.playback.load_script(pattern, &self.positions) {
            Ok(()) => self.editor.error = None,
            Err(e) => {
                self.editor.error = Some(e.clone());
                self.playback.error = Some(e);
            }
        }
    }

    pub fn open_pattern(&mut self, p: &Pattern) {
        self.s.code = p.to_source();
        self.run_editor();
    }

    pub fn save_editor_pattern(&mut self) {
        let p = self.editor_pattern();
        if let Err(e) = xmastree_core::PatternEngine::compile(&self.s.code, &self.positions, p.fps) {
            self.toast_error(format!("Not saved — fix the error first: {e}"));
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        match xmastree_core::library::Library::default().save(&p) {
            Ok(path) => self.toast(format!("Saved '{}' to {}", p.name, path.display())),
            Err(e) => self.toast_error(e),
        }
        #[cfg(target_arch = "wasm32")]
        {
            let slug = xmastree_core::pattern::slug(&p.name);
            self.s.user_patterns.retain(|q| xmastree_core::pattern::slug(&q.name) != slug);
            self.s.user_patterns.insert(0, p.clone());
            self.store_user_patterns();
            self.toast(format!("Saved '{}' in this browser", p.name));
        }
        self.reload_library();
    }

    pub fn delete_pattern(&mut self, name: &str) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = xmastree_core::library::Library::default().delete(name) {
            self.toast_error(e);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let slug = xmastree_core::pattern::slug(name);
            self.s.user_patterns.retain(|q| xmastree_core::pattern::slug(&q.name) != slug);
            self.store_user_patterns();
        }
        self.reload_library();
    }

    /// Render the editor's pattern to a GIFT CSV and save/download it.
    pub fn export_editor_csv(&mut self) {
        let p = self.editor_pattern();
        let mut engine = match xmastree_core::PatternEngine::compile(&self.s.code, &self.positions, p.fps) {
            Ok(e) => e,
            Err(e) => return self.toast_error(format!("Cannot export: {e}")),
        };
        let frames = ((p.duration * p.fps).round() as usize).clamp(1, 36_000);
        let mut anim = FrameAnimation::new(p.name.clone(), self.positions.len(), p.fps);
        let dt = 1.0 / p.fps as f64;
        for f in 0..frames {
            if let Err(e) = engine.step(f as f64 * dt, if f == 0 { 0.0 } else { dt }) {
                return self.toast_error(format!("Export stopped at frame {f}: {e}"));
            }
            anim.push_frame(&engine.colors());
        }
        let name = format!("{}.csv", xmastree_core::pattern::slug(&p.name));
        self.files.save(name, anim.to_csv().into_bytes());
        self.toast(format!("Exported {frames} frames ({}s at {} fps)", p.duration, p.fps));
    }

    // ---- Files ------------------------------------------------------------------------------

    fn handle_file(&mut self, purpose: Purpose, file: LoadedFile) {
        let purpose = if purpose == Purpose::Auto { classify(&file.name, &file.bytes) } else { purpose };
        match purpose {
            Purpose::Animation => match FrameAnimation::parse_csv(&file.name, &file.bytes) {
                Ok((mut anim, report)) => {
                    anim.fps = self.s.csv_fps;
                    let n = anim.led_count;
                    let frames = anim.frame_count();
                    self.playback.load_frames(Arc::new(anim));
                    self.s.tab = Tab::Patterns;
                    if self.s.narrow_view == NarrowView::Code {
                        self.s.narrow_view = NarrowView::Player;
                    }
                    let mut msg = format!("Loaded {} ({frames} frames, {n} LEDs)", file.name);
                    if n != self.positions.len() {
                        msg.push_str(&format!(
                            ". Note: the tree has {} LEDs; load the matching coordinates in the Tree tab.",
                            self.positions.len()
                        ));
                    }
                    if report.padded_rows + report.truncated_rows + report.bad_values > 0 {
                        msg.push_str(&format!(" ({} rows fixed up)", report.padded_rows + report.truncated_rows));
                    }
                    self.toast(msg);
                }
                Err(e) => self.toast_error(format!("{}: {e}", file.name)),
            },
            Purpose::Pattern => {
                let src = String::from_utf8_lossy(&file.bytes).to_string();
                let stem = file.name.trim_end_matches(".rhai").to_string();
                let p = Pattern::from_source(&src, &stem);
                self.open_pattern(&p);
                self.s.tab = Tab::Patterns;
                self.toast(format!("Opened {}", file.name));
            }
            Purpose::Tree | Purpose::Auto => {
                let text = String::from_utf8_lossy(&file.bytes).to_string();
                match Project::from_any(&text, &file.name) {
                    Ok(p) => {
                        let csv = !p.leds.is_empty() && p.controllers.is_empty() && file.name.to_ascii_lowercase().ends_with(".csv");
                        if csv {
                            // Coordinates only: keep the controllers.
                            self.project.leds = p.leds;
                            self.project.uncertain.clear();
                            self.toast(format!("Imported {} LED positions from {}", self.project.leds.len(), file.name));
                        } else {
                            self.project = p;
                            self.toast(format!("Opened tree {}", file.name));
                        }
                    }
                    Err(e) => self.toast_error(format!("{}: {e}", file.name)),
                }
            }
        }
    }

    // ---- Lights -----------------------------------------------------------------------------

    pub fn rebuild_output(&mut self) {
        self.output = Output::new(&self.project, self.sim.clone());
        self.output.set_brightness(self.s.brightness);
        self.scan.pending_gen = None;
    }

    pub fn set_brightness(&mut self, b: f32) {
        self.s.brightness = b.clamp(0.0, 1.0);
        self.output.set_brightness(self.s.brightness);
        self.playback_force_send();
    }

    fn playback_force_send(&mut self) {
        if self.s.live_output && !self.is_scanning() {
            let colors = self.playback.colors.clone();
            self.output.send(&colors);
        }
    }

    pub fn show_static(&mut self, name: &str, color: Rgb) {
        let n = self.project.controller_led_count().max(self.positions.len());
        self.playback.set_static(name, vec![color; n]);
        self.s.live_output = true;
        let colors = self.playback.colors.clone();
        self.output.send(&colors);
    }

    /// A scan owns the lights (also while paused), so patterns are not sent.
    pub fn is_scanning(&self) -> bool {
        self.scan
            .scanner
            .as_ref()
            .is_some_and(|s| !matches!(s.phase(), xmastree_core::calib::scan::Phase::Idle | xmastree_core::calib::scan::Phase::Done))
    }

    // ---- Per-frame logic --------------------------------------------------------------------

    fn sync_project(&mut self) {
        if self.project == self.applied_project {
            return;
        }
        let controllers_changed = self.project.controllers != self.applied_project.controllers;
        let leds_changed = self.project.leds != self.applied_project.leds;
        if controllers_changed {
            self.rebuild_output();
            self.sim_tree = Rc::new(make_sim_tree(&self.project));
            if matches!(self.s.camera, CameraChoice::Simulated) && self.scan.camera.is_some() {
                self.open_camera();
            }
        }
        if controllers_changed || leds_changed {
            self.positions = self.project.positions();
            if self.playback.is_script() {
                let was_playing = self.playback.playing;
                self.run_editor();
                self.playback.playing = was_playing;
            }
        }
        self.applied_project = self.project.clone();
        self.save_due = Some(self.now + 1.0);
        #[cfg(not(target_arch = "wasm32"))]
        {
            *self.mcp_snapshot.lock().unwrap() = self.project.clone();
        }
    }

    fn save_project_if_due(&mut self) {
        let Some(due) = self.save_due else { return };
        if self.now < due {
            return;
        }
        self.save_due = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = xmastree_core::library::default_project_path();
            if let Err(e) = xmastree_core::library::save_project(&path, &self.project) {
                self.toast_error(e);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Err(e) = web_store::set(web_store::TREE, &self.project.to_yaml()) {
            self.toast_error(format!("Could not save the tree: {e}"));
        }
    }

    /// Browser: store saved patterns under their own key right away.
    #[cfg(target_arch = "wasm32")]
    fn store_user_patterns(&mut self) {
        if let Ok(json) = serde_json::to_string(&self.s.user_patterns) {
            if let Err(e) = web_store::set(web_store::PATTERNS, &json) {
                self.toast_error(format!("Could not save patterns: {e}"));
            }
        }
    }

    pub fn open_camera(&mut self) {
        self.scan.camera = Some(crate::camera::open(&self.s.camera, &self.sim_tree, &self.sim, &self.ctx));
        self.scan.texture = None;
    }

    pub fn close_camera(&mut self) {
        if let Some(s) = &mut self.scan.scanner {
            s.stop();
        }
        self.scan.camera = None;
        self.scan.texture = None;
    }

    /// Camera frames, scanner commands and light updates for scanning.
    fn scan_logic(&mut self) {
        let now = self.now;
        let angle = self.current_scan_angle();
        let Some(cam) = &mut self.scan.camera else { return };
        cam.set_view_angle(angle);
        if let Some(frame) = cam.poll(now) {
            self.scan.frame_size = [frame.width, frame.height];
            if let Some(sc) = &mut self.scan.scanner {
                if sc.is_active() {
                    sc.view.aspect = frame.width as f32 / frame.height.max(1) as f32;
                    let gray = xmastree_core::calib::image::GrayImage::from_rgba(
                        frame.width,
                        frame.height,
                        &frame.rgba,
                        sc.settings.max_width,
                    );
                    sc.on_frame(&gray, frame.time);
                }
            }
            if now - self.scan.last_texture_update > 1.0 / 20.0 {
                self.scan.last_texture_update = now;
                let image = if self.scan.show_diff {
                    self.scan
                        .scanner
                        .as_ref()
                        .and_then(|s| s.last_diff.as_ref())
                        .map(|g| egui::ColorImage::from_rgba_unmultiplied([g.width, g.height], &g.to_rgba(3.0)))
                } else {
                    None
                }
                .unwrap_or_else(|| egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba));
                match &mut self.scan.texture {
                    Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                    None => {
                        self.scan.texture = Some(self.ctx.load_texture("camera", image, egui::TextureOptions::LINEAR));
                    }
                }
            }
        }

        // Lights for the scanner (or a single LED being identified).
        let n = self.project.controller_led_count();
        if let Some(sc) = &mut self.scan.scanner {
            if let Some(cmd) = sc.poll_command() {
                let frame = cmd.frame(n.max(sc.view.points.len()));
                let brightness = self.s.brightness;
                self.output.set_brightness(1.0);
                self.scan.pending_gen = Some(self.output.send(&frame));
                self.scan.pending_since = now;
                self.output.set_brightness(brightness);
            }
            if let Some(g) = self.scan.pending_gen {
                if self.output.applied(g) {
                    sc.command_applied(now);
                    self.scan.pending_gen = None;
                }
            }
            // Keep the project's copy of the view up to date.
            let progress = sc.progress().0;
            if progress != self.scan.last_progress || !sc.is_active() {
                self.scan.last_progress = progress;
                if let Some(idx) = self.scan.view_index {
                    if let Some(scan) = &mut self.project.scan {
                        if let Some(v) = scan.views.get_mut(idx) {
                            if *v != sc.view {
                                *v = sc.view.clone();
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn current_scan_angle(&self) -> f32 {
        if let Some(sc) = &self.scan.scanner {
            return sc.view.angle;
        }
        self.scan.new_view_angle
    }

    fn process_jobs(&mut self) {
        while let Ok(job) = self.jobs_rx.try_recv() {
            job(self);
        }
    }

    fn process_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            #[cfg(not(target_arch = "wasm32"))]
            match f.bytes() {
                Ok(bytes) => self.files.push(Purpose::Auto, LoadedFile { name, bytes }),
                Err(e) => self.toast_error(format!("{name}: {e}")),
            }
            #[cfg(target_arch = "wasm32")]
            {
                let files = self.files.clone();
                let ctx = ctx.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(bytes) = f.bytes_async().await {
                        files.push(Purpose::Auto, LoadedFile { name, bytes });
                        ctx.request_repaint();
                    }
                });
            }
        }
        for (purpose, file) in self.files.drain() {
            self.handle_file(purpose, file);
        }
        for m in self.files.drain_messages() {
            self.toast(m);
        }
    }

    /// Send requests to the Home Assistant app; `what` describes them for the result message.
    pub fn send_to_ha_app(&mut self, what: &str, requests: Vec<crate::output::AppRequest>) {
        let slot: crate::output::TextSlot = Arc::new(Mutex::new(None));
        self.ha_result = None;
        self.ha_pending = Some((what.to_string(), slot.clone()));
        crate::output::app_requests(self.s.ha_app_url.clone(), self.s.ha_app_token.clone(), requests, slot, self.ctx.clone());
    }

    fn poll_ha_app(&mut self) {
        let Some((what, slot)) = &self.ha_pending else { return };
        let Some(r) = slot.lock().unwrap().take() else { return };
        let what = what.clone();
        self.ha_pending = None;
        let (ok, msg) = match r {
            Ok(body) => {
                let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                if what == "check" {
                    let tree = &v["tree"];
                    (
                        true,
                        format!(
                            "Connected to xmastree app {}: tree '{}' with {} LEDs, {} patterns, {}{}",
                            v["version"].as_str().unwrap_or("?"),
                            tree["name"].as_str().unwrap_or(""),
                            tree["leds"].as_u64().unwrap_or(0),
                            v["patterns"].as_array().map_or(0, |a| a.len()),
                            v["status"].as_str().unwrap_or(""),
                            if v["mqtt"].as_bool() == Some(false) { ". MQTT broker not found: install Mosquitto so the light appears in Home Assistant" } else { "" }
                        ) + if tree["controllers"].as_array().is_none_or(|a| a.is_empty()) {
                            ". The app has no WLED controllers yet: press Send tree"
                        } else {
                            ""
                        },
                    )
                } else {
                    (true, what.clone())
                }
            }
            Err(e) => (false, e),
        };
        if ok { self.toast(msg.clone()) } else { self.toast_error(msg.clone()) }
        self.ha_result = Some((ok, msg));
    }

    /// Whether a real (not simulated) WLED controller is enabled, i.e. the tree is worth sending.
    pub fn has_real_controllers(&self) -> bool {
        self.project.controllers.iter().any(|c| c.enabled && !c.simulated)
    }

    /// The user's own (non built-in) patterns.
    pub fn user_patterns(&self) -> Vec<Pattern> {
        self.library.iter().filter(|p| !p.builtin).cloned().collect()
    }

    fn poll_info(&mut self) {
        let mut done = Vec::new();
        for (k, (idx, slot)) in self.info_slots.iter().enumerate() {
            if let Some(r) = slot.lock().unwrap().take() {
                done.push((k, *idx, r));
            }
        }
        for (k, idx, r) in done.into_iter().rev() {
            self.info_slots.remove(k);
            self.info_results.insert(idx, r);
        }
    }

    /// Everything that is not drawing; runs every frame (also while minimised).
    pub fn tick(&mut self, ctx: &egui::Context) {
        self.now = self.clock.elapsed().as_secs_f64();
        self.process_jobs();
        self.process_files(ctx);
        self.poll_info();
        self.poll_ha_app();
        self.sync_project();
        self.scan_logic();
        // Live coding: recompile shortly after the last edit.
        if let Some(t) = self.editor.last_edit {
            if self.s.live_coding && self.now - t > 0.6 {
                self.editor.last_edit = None;
                self.run_editor();
            }
        }
        self.playback.tick(self.now);
        if let Some(e) = &self.playback.error {
            if self.editor.error.as_ref() != Some(e) && self.playback.is_script() {
                self.editor.error = Some(e.clone());
            }
        }
        if self.playback.take_changed() && self.s.live_output && !self.is_scanning() {
            let colors = self.playback.colors.clone();
            self.output.send(&colors);
        }
        self.output.keepalive();
        self.save_project_if_due();
        self.toasts.retain(|t| t.until > self.now);

        let busy = self.playback.playing || self.scan.camera.is_some() || self.s.viewer.auto_rotate;
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    // ---- Drawing ----------------------------------------------------------------------------

    pub fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("🎄 xmastree").strong().size(17.0));
            ui.separator();
            let tabs = [
                (Tab::Tree, "🌲 Tree", "🌲"),
                (Tab::Scan, "📷 Scan", "📷"),
                (Tab::Patterns, "✨ Patterns", "✨"),
                (Tab::Ai, "💬 AI", "💬"),
            ];
            for (tab, label, icon) in tabs {
                let text = if self.narrow { icon } else { label };
                if ui.selectable_label(self.s.tab == tab, RichText::new(text).size(15.0)).clicked() {
                    self.s.tab = tab;
                }
            }
            if self.narrow {
                ui.end_row();
            } else {
                ui.separator();
            }
            let live = self.s.live_output;
            let label = match (live, self.narrow) {
                (true, false) => "💡 Lights ON",
                (false, false) => "💡 Lights off",
                (true, true) => "💡 ON",
                (false, true) => "💡 off",
            };
            let button = egui::Button::new(RichText::new(label).color(if live { Color32::from_rgb(255, 220, 120) } else { ui.visuals().weak_text_color() }))
                .selected(live);
            if ui
                .add(button)
                .on_hover_text("Send what you see to the real LEDs (WLED controllers in the Tree tab)")
                .clicked()
            {
                self.s.live_output = !live;
                if self.s.live_output {
                    self.playback_force_send();
                    if self.output.is_empty() {
                        self.toast("No controllers yet — add your WLED controller in the Tree tab.");
                    }
                } else {
                    self.output.blackout();
                }
            }
            let mut b = self.s.brightness;
            ui.spacing_mut().slider_width = if self.narrow { 120.0 } else { 100.0 };
            if ui
                .add(egui::Slider::new(&mut b, 0.0..=1.0).show_value(false).text("☀"))
                .on_hover_text("Output brightness")
                .changed()
            {
                self.set_brightness(b);
            }
            if !self.narrow {
                let errors = self.output.status().iter().filter(|s| s.error.is_some()).count();
                if errors > 0 && self.s.live_output {
                    ui.label(RichText::new(format!("⚠ {errors} controller(s) unreachable")).color(Color32::from_rgb(255, 150, 80)))
                        .on_hover_text("See the Tree tab for details");
                }
            }
        });
    }

    pub fn toasts_ui(&self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -12.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 24.0).min(420.0));
                for t in &self.toasts {
                    let fill = if t.error { Color32::from_rgb(110, 30, 30) } else { Color32::from_rgb(35, 45, 60) };
                    egui::Frame::popup(ui.style()).fill(fill).show(ui, |ui| {
                        ui.label(RichText::new(&t.text).color(Color32::WHITE));
                    });
                }
            });
    }

    pub fn guide_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_guide;
        egui::Window::new("Pattern guide")
            .open(&mut open)
            .default_size([620.0, 700.0])
            .vscroll(true)
            .show(ctx, |ui| {
                markdown(ui, xmastree_core::pattern::GUIDE);
            });
        self.show_guide = open;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_mcp(&mut self) {
        match crate::mcp_host::McpRuntime::start(self.ctx.clone(), self.jobs_tx.clone(), self.mcp_snapshot.clone()) {
            Ok(rt) => {
                self.mcp = Some(rt);
                self.mcp_error = None;
            }
            Err(e) => self.mcp_error = Some(e),
        }
    }
}

/// AI (MCP) actions, called on the UI thread by the desktop app's MCP host.
#[cfg(not(target_arch = "wasm32"))]
impl XmasApp {
    pub fn ai_play(&mut self, pattern: Pattern) -> Result<String, String> {
        let name = pattern.name.clone();
        self.s.code = pattern.to_source();
        let p = self.editor_pattern();
        self.playback.load_script(p, &self.positions).map_err(|e| {
            self.editor.error = Some(e.clone());
            e.to_string()
        })?;
        self.editor.error = None;
        self.s.tab = Tab::Patterns;
        let mut msg = format!("Playing '{name}' in the desktop app");
        if self.s.ai_may_light {
            self.s.live_output = true;
        }
        if self.is_scanning() {
            msg.push_str(" (a camera scan is running, so the tree keeps showing the scan until it finishes)");
        } else if self.s.live_output && !self.output.is_empty() {
            msg.push_str(" and on the tree");
        } else if self.output.is_empty() {
            msg.push_str(" (no light controllers are configured, so only the 3D preview shows it)");
        } else {
            msg.push_str(" (the user has switched sending to the lights off)");
        }
        self.toast(format!("💬 AI is playing '{name}'"));
        Ok(msg + ".")
    }

    pub fn ai_show(&mut self, name: String, colors: Vec<Rgb>) -> Result<String, String> {
        self.playback.set_static(name, colors);
        if self.s.ai_may_light {
            self.s.live_output = true;
        }
        self.playback_force_send();
        self.toast("💬 AI set the colours");
        Ok("Colours shown.".into())
    }

    pub fn ai_stop(&mut self, release: bool) -> Result<String, String> {
        let n = self.positions.len();
        self.playback.clear(n);
        if release {
            self.output.release();
            self.s.live_output = false;
        } else {
            self.output.blackout();
        }
        Ok(if release { "Stopped; WLED runs its own effects again.".into() } else { "Stopped; lights off.".into() })
    }

    pub fn ai_brightness(&mut self, b: f32) -> Result<String, String> {
        self.set_brightness(b);
        Ok(format!("Brightness {:.0}%", self.s.brightness * 100.0))
    }

    pub fn ai_status(&self) -> serde_json::Value {
        serde_json::json!({
            "host": "desktop app",
            "playing": self.playback.has_source().then(|| self.playback.name()),
            "paused": !self.playback.playing,
            "time_s": self.playback.time,
            "sending_to_lights": self.s.live_output,
            "brightness": self.s.brightness,
            "pattern_error": self.playback.error.as_ref().map(|e| e.to_string()),
            "log": self.playback.log.iter().rev().take(20).rev().collect::<Vec<_>>(),
            "controllers": self.output.status().iter().map(|l| serde_json::json!({
                "name": l.name, "protocol": l.protocol, "frames_sent": l.frames, "error": l.error
            })).collect::<Vec<_>>(),
            "scanning": self.is_scanning(),
        })
    }

}

/// Bigger text and touch targets for phones.
fn touch_style(style: &mut egui::Style) {
    use egui::{FontId, TextStyle};
    style.text_styles.insert(TextStyle::Body, FontId::proportional(16.0));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(16.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(14.0));
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(21.0));
    let s = &mut style.spacing;
    s.interact_size = egui::vec2(44.0, 34.0);
    s.button_padding = egui::vec2(10.0, 7.0);
    s.item_spacing = egui::vec2(9.0, 9.0);
    s.icon_width = 20.0;
    s.icon_width_inner = 11.0;
    s.combo_height = 320.0;
    s.scroll.bar_width = 8.0;
}

fn make_sim_tree(project: &Project) -> VirtualTree {
    let n = project.controller_led_count().max(1);
    VirtualTree::new(synthetic_tree(n, 7))
}

/// Very small Markdown renderer for the guide: headings, code blocks, tables, bullets.
pub fn markdown(ui: &mut Ui, text: &str) {
    let mut in_code = false;
    let mut code = String::new();
    for line in text.lines() {
        if line.starts_with("```") {
            if in_code {
                let job = crate::editor::highlight(code.trim_end(), None, ui.visuals().dark_mode, 12.0);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.label(job);
                });
                code.clear();
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            code.push_str(line);
            code.push('\n');
            continue;
        }
        let l = line.trim_end();
        if let Some(h) = l.strip_prefix("### ") {
            ui.add_space(6.0);
            ui.label(RichText::new(h).strong().size(15.0));
        } else if let Some(h) = l.strip_prefix("## ") {
            ui.add_space(10.0);
            ui.label(RichText::new(h).strong().size(18.0));
        } else if let Some(h) = l.strip_prefix("# ") {
            ui.label(RichText::new(h).strong().size(22.0));
        } else if l.starts_with('|') {
            if l.contains("---") {
                continue;
            }
            let cells: Vec<&str> = l.trim_matches('|').split('|').map(str::trim).collect();
            ui.horizontal_wrapped(|ui| {
                for (k, c) in cells.iter().enumerate() {
                    let c = c.replace('`', "");
                    if k == 0 {
                        ui.label(RichText::new(c).monospace().strong());
                    } else {
                        ui.label(c);
                    }
                }
            });
        } else if l.is_empty() {
            ui.add_space(4.0);
        } else {
            let bullet = l.starts_with("* ") || l.starts_with("- ");
            let body = if bullet { &l[2..] } else { l };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if bullet {
                    ui.label("•  ");
                }
                for (k, part) in body.split('`').enumerate() {
                    let part = part.replace("**", "");
                    if k % 2 == 1 {
                        ui.label(RichText::new(part).monospace().color(ui.visuals().strong_text_color()));
                    } else {
                        ui.label(part);
                    }
                }
            });
        }
    }
}

impl eframe::App for XmasApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.tour_tick(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.narrow = ctx.content_rect().width() < 720.0;
        // Bigger text and touch targets on phones, for panels and floating windows alike.
        if self.narrow != self.touch_style_on {
            self.touch_style_on = self.narrow;
            let narrow = self.narrow;
            ctx.all_styles_mut(|s| {
                if narrow {
                    touch_style(s);
                } else {
                    let d = egui::Style::default();
                    s.text_styles = d.text_styles;
                    s.spacing = d.spacing;
                }
            });
            *ui.style_mut() = (*ctx.global_style()).clone();
        }
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.add_space(2.0);
            self.top_bar(ui);
            ui.add_space(2.0);
        });
        match self.s.tab {
            Tab::Tree => self.tree_tab(ui),
            Tab::Scan => self.scan_tab(ui),
            Tab::Patterns => self.patterns_tab(ui),
            Tab::Ai => self.ai_tab(ui),
        }
        self.guide_window(&ctx);
        self.export_window(&ctx);
        self.toasts_ui(&ctx);
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // The tree is stored separately (file on desktop, its own key in the browser).
        self.s.project = None;
        eframe::set_value(storage, eframe::APP_KEY, &self.s);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = web_store::set(web_store::TREE, &self.project.to_yaml());
            self.store_user_patterns();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.save_due.is_some() {
            let _ = xmastree_core::library::save_project(&xmastree_core::library::default_project_path(), &self.project);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.s.live_output {
            self.output.release();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.mcp = None;
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }
}
