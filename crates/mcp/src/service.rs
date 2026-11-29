//! `xmastree-cli serve`: an always-on pattern player, packaged as a Home Assistant app.
//!
//! * Streams patterns to the WLED controllers with DDP at full frame rate.
//! * Appears in Home Assistant through MQTT discovery as one light ("Xmas tree") whose
//!   effect list holds every pattern, plus a status sensor.
//! * Takes the tree and patterns from the xmastree web app over a small HTTP API, which also
//!   serves MCP (`/mcp`) so AI assistants can design patterns for the tree.
//! * Remembers what was playing and resumes it after a restart.
//!
//! Everything lives in one data directory: `tree.yaml`, `patterns/*.rhai`, `state.json`
//! (and, inside Home Assistant, the app's `options.json`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use xmastree_core::library::{Library, load_project, save_project};
use xmastree_core::pattern::{builtin_patterns, slug};
use xmastree_core::player::{PlaySource, Player};
use xmastree_core::{Pattern, PatternEngine, Project, Rgb};

use crate::{Host, McpServer};

pub const DEFAULT_PORT: u16 = 8099;
const TOPIC: &str = "xmastree";
const MAX_BODY: u64 = 4 * 1024 * 1024;

/// What to do with the lights when playback stops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WhenStopped {
    /// Hand the lights back to WLED's own effect (or its off state).
    #[default]
    Release,
    /// Keep them dark.
    Blackout,
}

#[derive(Clone, Debug, Default)]
pub struct MqttConfig {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub discovery_prefix: String,
}

#[derive(Clone, Debug)]
pub struct ServeConfig {
    pub data_dir: PathBuf,
    pub port: u16,
    /// Require `Authorization: Bearer <token>` for changes when set.
    pub token: Option<String>,
    pub when_stopped: WhenStopped,
    pub mqtt: Option<MqttConfig>,
}

/// Persisted playback state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub on: bool,
    pub pattern: Option<String>,
    /// 0..1
    pub brightness: f32,
}

impl Default for State {
    fn default() -> Self {
        Self { on: false, pattern: None, brightness: 0.8 }
    }
}

pub struct Service {
    cfg: ServeConfig,
    library: Library,
    player: Mutex<Player>,
    project: Mutex<Project>,
    state: Mutex<State>,
    status: Mutex<String>,
    /// A pattern that was sent to play without being saved (e.g. by an AI assistant).
    adhoc: Mutex<Option<Pattern>>,
    mqtt: Mutex<Option<Client>>,
}

fn log(msg: impl AsRef<str>) {
    println!("{}", msg.as_ref());
}

impl Service {
    pub fn new(cfg: ServeConfig) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&cfg.data_dir);
        let tree_path = cfg.data_dir.join("tree.yaml");
        let project = if tree_path.exists() {
            load_project(&tree_path).unwrap_or_else(|e| {
                log(format!("Could not read {}: {e}", tree_path.display()));
                Project::default()
            })
        } else {
            log("No tree yet: send it from the xmastree web app (Tree tab, Home Assistant app section).");
            Project::default()
        };
        let state: State = std::fs::read_to_string(cfg.data_dir.join("state.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let player = Player::spawn(project.clone(), None);
        player.set_brightness(state.brightness);
        let library = Library::open(cfg.data_dir.join("patterns"));
        let svc = Arc::new(Self {
            cfg,
            library,
            player: Mutex::new(player),
            project: Mutex::new(project),
            state: Mutex::new(state.clone()),
            status: Mutex::new("Stopped".into()),
            adhoc: Mutex::new(None),
            mqtt: Mutex::new(None),
        });
        if state.on {
            if let Err(e) = svc.start(state.pattern.clone()) {
                log(format!("Could not resume: {e}"));
            }
        }
        svc
    }

    fn tree_path(&self) -> PathBuf {
        self.cfg.data_dir.join("tree.yaml")
    }

    fn save_state(&self) {
        let st = self.state.lock().unwrap().clone();
        if let Ok(text) = serde_json::to_string_pretty(&st) {
            let path = self.cfg.data_dir.join("state.json");
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn status_text(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    pub fn pattern_names(&self) -> Vec<String> {
        self.library.all().into_iter().map(|p| p.name).collect()
    }

    fn find_pattern(&self, name: &str) -> Option<Pattern> {
        if let Some(p) = self.adhoc.lock().unwrap().as_ref().filter(|p| slug(&p.name) == slug(name)) {
            return Some(p.clone());
        }
        self.library.find(name)
    }

    /// Play `name` (or the last/first pattern) and switch on.
    pub fn start(&self, name: Option<String>) -> Result<String, String> {
        let name = name
            .or_else(|| self.state.lock().unwrap().pattern.clone())
            .or_else(|| builtin_patterns().first().map(|p| p.name.clone()))
            .ok_or("No patterns available")?;
        let pattern = self.find_pattern(&name).ok_or_else(|| format!("No pattern called '{name}'"))?;
        self.play_pattern_now(pattern)
    }

    fn play_pattern_now(&self, pattern: Pattern) -> Result<String, String> {
        let name = pattern.name.clone();
        let no_lights = self.project.lock().unwrap().controller_led_count() == 0;
        self.player.lock().unwrap().play(PlaySource::Pattern(pattern))?;
        {
            let mut st = self.state.lock().unwrap();
            st.on = true;
            st.pattern = Some(name.clone());
        }
        *self.status.lock().unwrap() = if no_lights {
            format!("Playing {name}, but there are no WLED controllers yet: send the tree from the web app")
        } else {
            format!("Playing {name}")
        };
        self.save_state();
        self.publish_state();
        log(if no_lights {
            format!("Playing {name}, but no WLED controllers are set up: send the tree from the web app")
        } else {
            format!("Playing {name}")
        });
        Ok(format!("Playing '{name}' on the tree."))
    }

    pub fn stop(&self) {
        self.player.lock().unwrap().stop(self.cfg.when_stopped == WhenStopped::Release);
        self.state.lock().unwrap().on = false;
        *self.status.lock().unwrap() = "Stopped".into();
        self.save_state();
        self.publish_state();
        log("Stopped");
    }

    pub fn set_brightness(&self, b: f32) {
        let b = b.clamp(0.0, 1.0);
        self.player.lock().unwrap().set_brightness(b);
        self.state.lock().unwrap().brightness = b;
        self.save_state();
        self.publish_state();
    }

    /// Apply a partial state change: `{"on": bool, "pattern": "...", "brightness": 0..1}`.
    pub fn apply(&self, on: Option<bool>, pattern: Option<String>, brightness: Option<f32>) -> Result<(), String> {
        if let Some(b) = brightness {
            self.set_brightness(b);
        }
        match (on, pattern) {
            (Some(false), _) => self.stop(),
            (_, Some(p)) => {
                self.start(Some(p))?;
            }
            (Some(true), None) => {
                self.start(None)?;
            }
            (None, None) => {}
        }
        Ok(())
    }

    pub fn set_tree(&self, text: &str) -> Result<String, String> {
        let p = Project::from_any(text, "tree.yaml")?;
        if p.controllers.is_empty() {
            return Err("The tree has no WLED controllers".into());
        }
        save_project(&self.tree_path(), &p)?;
        let summary = format!(
            "Tree '{}' saved: {} LEDs on {} controller(s){}",
            p.name,
            p.led_count(),
            p.controllers.iter().filter(|c| c.enabled).count(),
            if p.has_positions() { "" } else { " (not scanned yet)" }
        );
        *self.project.lock().unwrap() = p.clone();
        self.player.lock().unwrap().set_project(p);
        // Patterns are compiled against the positions, so restart the current one.
        if self.state().on {
            let _ = self.start(None);
        }
        log(&summary);
        Ok(summary)
    }

    /// Save a pattern (Rhai source with optional metadata header); validated first.
    pub fn save_pattern(&self, source: &str, name: Option<&str>) -> Result<Pattern, String> {
        let mut p = Pattern::from_source(source, name.unwrap_or("Pattern"));
        if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
            p.name = n.trim().to_string();
        }
        let positions = self.project.lock().unwrap().positions();
        let mut engine = PatternEngine::compile(&p.code, &positions, p.fps).map_err(|e| e.to_string())?;
        for f in 0..10 {
            engine.step(f as f64 / 10.0, 0.1).map_err(|e| e.to_string())?;
        }
        self.library.save(&p)?;
        log(format!("Saved pattern {}", p.name));
        self.publish_discovery();
        Ok(p)
    }

    pub fn delete_pattern(&self, name: &str) -> Result<(), String> {
        self.library.delete(name)?;
        self.publish_discovery();
        Ok(())
    }

    pub fn info(&self) -> Value {
        let p = self.project.lock().unwrap().clone();
        let st = self.state();
        let player = self.player.lock().unwrap().status();
        json!({
            "app": "xmastree",
            "version": env!("CARGO_PKG_VERSION"),
            "tree": {
                "name": p.name,
                "leds": p.led_count(),
                "scanned": p.has_positions(),
                "controllers": p.controllers.iter().map(|c| json!({"name": c.display_name(), "host": c.host, "leds": c.led_count})).collect::<Vec<_>>(),
            },
            "state": st,
            "status": self.status_text(),
            "fps": player.fps,
            "controllers": player.controllers,
            "patterns": self.library.all().iter().map(|p| json!({"name": p.name, "description": p.description, "builtin": p.builtin})).collect::<Vec<_>>(),
            "mqtt": self.cfg.mqtt.is_some(),
            "auth": self.cfg.token.is_some(),
        })
    }

    /// Notice runtime errors in the playing pattern.
    fn watch_player(self: &Arc<Self>) {
        let svc = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let st = svc.player.lock().unwrap().status();
                if let (Some(err), true) = (st.error, svc.state().on && st.playing.is_none()) {
                    let name = svc.state().pattern.unwrap_or_default();
                    *svc.status.lock().unwrap() = format!("Error in {name}: {err}");
                    log(format!("Pattern {name} stopped with an error: {err}"));
                    svc.state.lock().unwrap().on = false;
                    svc.save_state();
                    svc.publish_state();
                }
            }
        });
    }

    // ---- MQTT ---------------------------------------------------------------------------------

    fn device() -> Value {
        json!({
            "identifiers": ["xmastree"],
            "name": "Xmas tree",
            "manufacturer": "xmastree",
            "model": "WLED pattern player",
            "sw_version": env!("CARGO_PKG_VERSION"),
        })
    }

    /// Discovery messages: `(topic, retained JSON payload)`.
    pub fn discovery_messages(&self, prefix: &str) -> Vec<(String, String)> {
        let avail = json!([{ "topic": format!("{TOPIC}/availability") }]);
        let light = json!({
            "name": null,
            "unique_id": "xmastree_light",
            "schema": "json",
            "command_topic": format!("{TOPIC}/light/set"),
            "state_topic": format!("{TOPIC}/light/state"),
            "availability": avail,
            "brightness": true,
            "effect": true,
            "effect_list": self.pattern_names(),
            "supported_color_modes": ["brightness"],
            "icon": "mdi:pine-tree",
            "device": Self::device(),
        });
        let status = json!({
            "name": "Status",
            "unique_id": "xmastree_status",
            "state_topic": format!("{TOPIC}/status"),
            "availability": avail,
            "icon": "mdi:information-outline",
            "entity_category": "diagnostic",
            "device": Self::device(),
        });
        vec![
            (format!("{prefix}/light/xmastree/light/config"), light.to_string()),
            (format!("{prefix}/sensor/xmastree/status/config"), status.to_string()),
        ]
    }

    pub fn light_state_json(&self) -> String {
        let st = self.state();
        let mut v = json!({
            "state": if st.on { "ON" } else { "OFF" },
            "brightness": (st.brightness * 255.0).round() as u32,
            "color_mode": "brightness",
        });
        if let Some(p) = st.pattern {
            v["effect"] = json!(p);
        }
        v.to_string()
    }

    /// Handle a light command from Home Assistant (JSON schema).
    pub fn handle_light_command(&self, payload: &[u8]) -> Result<(), String> {
        let v: Value = serde_json::from_slice(payload).map_err(|e| format!("bad command: {e}"))?;
        let on = v.get("state").and_then(Value::as_str).map(|s| s.eq_ignore_ascii_case("ON"));
        let brightness = v.get("brightness").and_then(Value::as_f64).map(|b| (b / 255.0) as f32);
        let effect = v.get("effect").and_then(Value::as_str).map(str::to_string);
        // Changing only the brightness of a light that is off should not switch it on.
        let on = if on == Some(true) && effect.is_none() && self.state().on { None } else { on };
        self.apply(on, effect, brightness)
    }

    fn publish(&self, topic: &str, payload: String) {
        if let Some(c) = self.mqtt.lock().unwrap().as_ref() {
            let _ = c.try_publish(topic, QoS::AtLeastOnce, true, payload);
        }
    }

    fn publish_state(&self) {
        self.publish(&format!("{TOPIC}/light/state"), self.light_state_json());
        self.publish(&format!("{TOPIC}/status"), self.status_text());
    }

    fn publish_discovery(&self) {
        let Some(m) = &self.cfg.mqtt else { return };
        for (topic, payload) in self.discovery_messages(&m.discovery_prefix) {
            self.publish(&topic, payload);
        }
        self.publish(&format!("{TOPIC}/availability"), "online".into());
        self.publish_state();
    }

    fn run_mqtt(self: &Arc<Self>, m: MqttConfig) {
        let svc = self.clone();
        std::thread::spawn(move || {
            // Inside Home Assistant the broker is reached by name; fall back to the host's
            // published port when that name does not resolve from the app's network.
            let host = if std::net::ToSocketAddrs::to_socket_addrs(&(m.host.as_str(), m.port)).is_ok() {
                m.host.clone()
            } else {
                log(format!("MQTT host {} does not resolve; trying 127.0.0.1", m.host));
                "127.0.0.1".to_string()
            };
            let mut opts = MqttOptions::new("xmastree", host.clone(), m.port);
            opts.set_keep_alive(Duration::from_secs(30));
            opts.set_last_will(LastWill::new(format!("{TOPIC}/availability"), "offline", QoS::AtLeastOnce, true));
            if let (Some(u), Some(p)) = (&m.username, &m.password) {
                opts.set_credentials(u, p);
            }
            let (client, mut conn) = Client::new(opts, 64);
            *svc.mqtt.lock().unwrap() = Some(client.clone());
            let set_topic = format!("{TOPIC}/light/set");
            let ha_status = format!("{}/status", m.discovery_prefix);
            let mut reported_error = false;
            for event in conn.iter() {
                match event {
                    Ok(Event::Incoming(Packet::ConnAck(_))) => {
                        log(format!("Connected to MQTT broker {host}:{}", m.port));
                        reported_error = false;
                        let _ = client.subscribe(&set_topic, QoS::AtLeastOnce);
                        let _ = client.subscribe(&ha_status, QoS::AtLeastOnce);
                        svc.publish_discovery();
                    }
                    Ok(Event::Incoming(Packet::Publish(p))) => {
                        if p.topic == set_topic {
                            if let Err(e) = svc.handle_light_command(&p.payload) {
                                log(format!("Command failed: {e}"));
                                *svc.status.lock().unwrap() = e;
                                svc.publish_state();
                            }
                        } else if p.topic == ha_status && p.payload.as_ref() == b"online".as_slice() {
                            // Home Assistant restarted: announce the entities again.
                            svc.publish_discovery();
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if !reported_error {
                            log(format!("MQTT connection problem ({e}); retrying"));
                            reported_error = true;
                        }
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
            }
        });
    }

    // ---- HTTP API -----------------------------------------------------------------------------

    fn authorized(&self, req: &tiny_http::Request) -> bool {
        let Some(token) = &self.cfg.token else { return true };
        header(req, "Authorization").is_some_and(|h| h.trim() == format!("Bearer {token}"))
    }

    fn handle_http(self: &Arc<Self>, mut req: tiny_http::Request, mcp: &McpServer) {
        let method = req.method().clone();
        let url = req.url().to_string();
        let path = url.split('?').next().unwrap_or("").trim_end_matches('/').to_string();
        let query = url.split_once('?').map(|(_, q)| q.to_string()).unwrap_or_default();
        if method == tiny_http::Method::Options {
            return reply(req, 204, String::new(), "text/plain");
        }
        let public = method == tiny_http::Method::Get && (path.is_empty() || path == "/api/info");
        if !public && !self.authorized(&req) {
            return reply(req, 401, json!({"error": "Missing or wrong access token"}).to_string(), "application/json");
        }
        let mut body = String::new();
        if req.as_reader().take(MAX_BODY).read_to_string(&mut body).is_err() {
            return reply(req, 400, json!({"error": "Body is not UTF-8 text"}).to_string(), "application/json");
        }
        use tiny_http::Method::*;
        let result: Result<Value, (u16, String)> = match (&method, path.as_str()) {
            (Get, "") => {
                return reply(req, 200, LANDING.to_string(), "text/html; charset=utf-8");
            }
            (Get, "/api/info") => Ok(self.info()),
            (Get, "/api/state") => Ok(json!({"state": self.state(), "status": self.status_text()})),
            (Post, "/api/state") => match serde_json::from_str::<Value>(&body) {
                Ok(v) => self
                    .apply(
                        v.get("on").and_then(Value::as_bool),
                        v.get("pattern").and_then(Value::as_str).map(str::to_string),
                        v.get("brightness").and_then(Value::as_f64).map(|b| b as f32),
                    )
                    .map(|_| json!({"state": self.state(), "status": self.status_text()}))
                    .map_err(|e| (400, e)),
                Err(e) => Err((400, e.to_string())),
            },
            (Put, "/api/tree") | (Post, "/api/tree") => {
                self.set_tree(&body).map(|s| json!({"ok": true, "message": s})).map_err(|e| (400, e))
            }
            (Get, "/api/tree") => {
                return reply(req, 200, self.project.lock().unwrap().to_yaml(), "application/yaml");
            }
            (Get, "/api/patterns") => Ok(json!(self.library.all().iter().map(|p| json!({
                "name": p.name, "description": p.description, "builtin": p.builtin
            })).collect::<Vec<_>>())),
            (Put, "/api/patterns") | (Post, "/api/patterns") => {
                let name = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("name="))
                    .map(|n| percent_decode(n));
                self.save_pattern(&body, name.as_deref())
                    .map(|p| json!({"ok": true, "name": p.name}))
                    .map_err(|e| (400, e))
            }
            (Delete, p) if p.starts_with("/api/patterns/") => {
                let name = percent_decode(&p["/api/patterns/".len()..]);
                self.delete_pattern(&name).map(|_| json!({"ok": true})).map_err(|e| (404, e))
            }
            (Post, "/mcp") => {
                return match mcp.handle(&body) {
                    Some(r) => reply(req, 200, r, "application/json"),
                    None => reply(req, 202, String::new(), "text/plain"),
                };
            }
            _ => Err((404, "Not found".into())),
        };
        match result {
            Ok(v) => reply(req, 200, v.to_string(), "application/json"),
            Err((code, msg)) => reply(req, code, json!({"error": msg}).to_string(), "application/json"),
        }
    }

    /// Run until the process is stopped.
    pub fn run(self: &Arc<Self>) -> Result<(), String> {
        let http = tiny_http::Server::http(("0.0.0.0", self.cfg.port))
            .map_err(|e| format!("Cannot listen on port {}: {e}", self.cfg.port))?;
        log(format!(
            "xmastree {} listening on port {} (data in {}){}",
            env!("CARGO_PKG_VERSION"),
            self.cfg.port,
            self.cfg.data_dir.display(),
            if self.cfg.token.is_some() { ", access token required" } else { "" }
        ));
        if let Some(m) = self.cfg.mqtt.clone() {
            self.run_mqtt(m);
        } else {
            log("No MQTT broker configured: the Home Assistant entities are not available (install the Mosquitto broker app).");
        }
        self.watch_player();
        let mcp = Arc::new(McpServer::new(Arc::new(ServiceHost(self.clone()))));
        for req in http.incoming_requests() {
            let svc = self.clone();
            let mcp = mcp.clone();
            std::thread::spawn(move || svc.handle_http(req, &mcp));
        }
        Ok(())
    }
}

const LANDING: &str = "<!doctype html><meta charset=utf-8><title>xmastree</title>\
<body style=\"font-family:sans-serif;background:#10141e;color:#ddd;max-width:40em;margin:3em auto\">\
<h1>🎄 xmastree app</h1><p>This Home Assistant app plays your xmastree patterns on the WLED controllers.</p>\
<p>Design patterns and send your tree and patterns here from the \
<a style=\"color:#8cf\" href=\"https://smolvarsmyr.github.io/xmastree/\">xmastree web app</a> \
(Tree tab → Home Assistant app). In Home Assistant, use the <b>Xmas tree</b> light: its effect list holds the patterns.</p>\
<p>API: <code>/api/info</code>, <code>/api/state</code>, <code>/api/tree</code>, <code>/api/patterns</code>, MCP at <code>/mcp</code>.</p></body>";

fn header(req: &tiny_http::Request, name: &str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}

fn reply(req: tiny_http::Request, status: u16, body: String, content_type: &str) {
    let mut resp = tiny_http::Response::from_string(body).with_status_code(status);
    for (k, v) in [
        ("Content-Type", content_type),
        // The web app runs on another origin (GitHub Pages) and talks to this app directly.
        ("Access-Control-Allow-Origin", "*"),
        ("Access-Control-Allow-Methods", "GET, POST, PUT, DELETE, OPTIONS"),
        ("Access-Control-Allow-Headers", "Content-Type, Authorization"),
        ("Access-Control-Allow-Private-Network", "true"),
        ("Access-Control-Max-Age", "600"),
    ] {
        if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            resp = resp.with_header(h);
        }
    }
    let _ = req.respond(resp);
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The MCP host view of the service, so AI assistants can drive the tree through the app.
struct ServiceHost(Arc<Service>);

impl Host for ServiceHost {
    fn kind(&self) -> &'static str {
        "Home Assistant app"
    }

    fn project(&self) -> Project {
        self.0.project.lock().unwrap().clone()
    }

    fn library(&self) -> Library {
        self.0.library.clone()
    }

    fn play_pattern(&self, pattern: Pattern) -> Result<String, String> {
        if self.0.library.find(&pattern.name).is_none_or(|p| p.code != pattern.code) {
            *self.0.adhoc.lock().unwrap() = Some(pattern.clone());
        }
        self.0.play_pattern_now(pattern)
    }

    fn show_colors(&self, name: String, colors: Vec<Rgb>) -> Result<String, String> {
        self.0.player.lock().unwrap().play(PlaySource::Solid { name: name.clone(), colors })?;
        *self.0.status.lock().unwrap() = name;
        self.0.publish_state();
        Ok("Colours shown.".into())
    }

    fn stop(&self, release: bool) -> Result<String, String> {
        self.0.player.lock().unwrap().stop(release);
        self.0.state.lock().unwrap().on = false;
        *self.0.status.lock().unwrap() = "Stopped".into();
        self.0.save_state();
        self.0.publish_state();
        Ok("Stopped.".into())
    }

    fn set_brightness(&self, brightness: f32) -> Result<String, String> {
        self.0.set_brightness(brightness);
        Ok(format!("Brightness {:.0}%", brightness * 100.0))
    }

    fn status(&self) -> Value {
        self.0.info()
    }

    fn pattern_saved(&self, _pattern: &Pattern) {
        self.0.publish_discovery();
    }
}

/// Settings of the Home Assistant app (`/data/options.json`).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AppOptions {
    api_token: String,
    when_stopped: WhenStopped,
}

/// Ask the Home Assistant Supervisor for the MQTT broker the user installed.
fn supervisor_mqtt() -> Option<MqttConfig> {
    let token = std::env::var("SUPERVISOR_TOKEN").ok()?;
    let agent = xmastree_core::net::http_agent(Duration::from_secs(5));
    let mut resp = agent
        .get("http://supervisor/services/mqtt")
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| log(format!("No MQTT service from Home Assistant ({e}); is the Mosquitto broker app installed?")))
        .ok()?;
    let v: Value = serde_json::from_str(&resp.body_mut().read_to_string().ok()?).ok()?;
    let d = v.get("data")?;
    Some(MqttConfig {
        host: d.get("host")?.as_str()?.to_string(),
        port: d.get("port").and_then(Value::as_u64).unwrap_or(1883) as u16,
        username: d.get("username").and_then(Value::as_str).map(str::to_string),
        password: d.get("password").and_then(Value::as_str).map(str::to_string),
        discovery_prefix: "homeassistant".into(),
    })
}

/// Build the configuration when running as a Home Assistant app.
pub fn addon_config(data_dir: &Path, port: u16) -> ServeConfig {
    let opts: AppOptions = std::fs::read_to_string(data_dir.join("options.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    ServeConfig {
        data_dir: data_dir.to_path_buf(),
        port,
        token: Some(opts.api_token.trim().to_string()).filter(|t| !t.is_empty()),
        when_stopped: opts.when_stopped,
        mqtt: supervisor_mqtt(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "xmastree-serve-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn cfg(dir: &Path, port: u16, token: Option<&str>) -> ServeConfig {
        ServeConfig {
            data_dir: dir.to_path_buf(),
            port,
            token: token.map(str::to_string),
            when_stopped: WhenStopped::Release,
            mqtt: None,
        }
    }

    const TREE: &str = "name: \"Test\"\ncontrollers:\n  - name: \"sim\"\n    host: \"simulator\"\n    led_count: 20\n    simulated: true\nleds: []\n";

    #[test]
    fn light_commands_and_state_survive_restart() {
        let dir = temp_dir("state");
        let svc = Service::new(cfg(&dir, 0, None));
        svc.set_tree(TREE).unwrap();
        svc.handle_light_command(br#"{"state":"ON","effect":"Fire","brightness":128}"#).unwrap();
        let st = svc.state();
        assert!(st.on);
        assert_eq!(st.pattern.as_deref(), Some("Fire"));
        assert!((st.brightness - 128.0 / 255.0).abs() < 1e-3);
        let light: Value = serde_json::from_str(&svc.light_state_json()).unwrap();
        assert_eq!(light["effect"], "Fire");
        assert_eq!(light["state"], "ON");
        // Brightness only, while on: stays on with the same pattern.
        svc.handle_light_command(br#"{"state":"ON","brightness":255}"#).unwrap();
        assert_eq!(svc.state().pattern.as_deref(), Some("Fire"));
        assert!(svc.handle_light_command(br#"{"state":"ON","effect":"Nope"}"#).is_err());
        drop(svc);
        // A new service (after a restart) resumes from the saved state.
        let again = Service::new(cfg(&dir, 0, None));
        assert!(again.state().on);
        assert!(again.status_text().starts_with("Playing Fire"));
        again.handle_light_command(br#"{"state":"OFF"}"#).unwrap();
        assert!(!again.state().on);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn discovery_lists_patterns() {
        let dir = temp_dir("disc");
        let svc = Service::new(cfg(&dir, 0, None));
        svc.save_pattern("// name: My Glow\nfn pixel(led, t) { RED }", None).unwrap();
        let msgs = svc.discovery_messages("homeassistant");
        let light: Value = serde_json::from_str(&msgs[0].1).unwrap();
        assert_eq!(msgs[0].0, "homeassistant/light/xmastree/light/config");
        let effects: Vec<&str> = light["effect_list"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(effects.contains(&"My Glow") && effects.contains(&"Fireworks"));
        assert!(svc.save_pattern("fn pixel(led, t) { nope( }", Some("Broken")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn http_api_with_token() {
        let dir = temp_dir("http");
        let port = 47900 + (std::process::id() % 50) as u16;
        let svc = Service::new(cfg(&dir, port, Some("s3cret")));
        let s2 = svc.clone();
        std::thread::spawn(move || {
            let _ = s2.run();
        });
        std::thread::sleep(Duration::from_millis(300));
        let agent = xmastree_core::net::http_agent(Duration::from_secs(5));
        let base = format!("http://127.0.0.1:{port}");
        // Info is public; changes need the token.
        let mut r = agent.get(format!("{base}/api/info")).call().unwrap();
        assert!(r.body_mut().read_to_string().unwrap().contains("\"app\":\"xmastree\""));
        assert!(agent.put(format!("{base}/api/tree")).send(TREE).is_err());
        let auth = "Bearer s3cret";
        agent.put(format!("{base}/api/tree")).header("Authorization", auth).send(TREE).unwrap();
        agent
            .put(format!("{base}/api/patterns?name=Sent%20from%20app"))
            .header("Authorization", auth)
            .send("fn pixel(led, t) { BLUE }")
            .unwrap();
        let mut r = agent
            .post(format!("{base}/api/state"))
            .header("Authorization", auth)
            .send(r#"{"pattern":"Sent from app","brightness":0.5}"#)
            .unwrap();
        let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
        assert_eq!(v["state"]["pattern"], "Sent from app");
        assert_eq!(v["state"]["on"], true);
        // MCP is served too.
        let mut r = agent
            .post(format!("{base}/mcp"))
            .header("Authorization", auth)
            .content_type("application/json")
            .send(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_tree_info","arguments":{}}}"#)
            .unwrap();
        assert!(r.body_mut().read_to_string().unwrap().contains("led_count"));
        agent.delete(format!("{base}/api/patterns/sent-from-app")).header("Authorization", auth).call().unwrap();
        assert!(!svc.pattern_names().contains(&"Sent from app".to_string()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decoding() {
        assert_eq!(percent_decode("Sent%20from+app%C3%A6"), "Sent from appæ");
        assert_eq!(percent_decode("100%"), "100%");
    }
}
