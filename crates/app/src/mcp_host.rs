//! The desktop app as an MCP host: AI tool calls arrive on the HTTP thread and are executed
//! on the UI thread, so patterns show up live in the 3D view (and on the tree).

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use xmastree_core::library::{Library, gui_lock_path};
use xmastree_core::{Pattern, Project, Rgb};
use xmastree_mcp::{AppLock, DEFAULT_PORT, Host, HttpServer, McpServer};

use crate::app::{Job, XmasApp};

pub struct GuiHost {
    jobs: Mutex<Sender<Job>>,
    ctx: egui::Context,
    snapshot: Arc<Mutex<Project>>,
    log: Arc<Mutex<Vec<String>>>,
}

impl GuiHost {
    fn run<R: Send + 'static>(&self, what: &str, f: impl FnOnce(&mut XmasApp) -> R + Send + 'static) -> Result<R, String> {
        self.note(what);
        let (tx, rx) = std::sync::mpsc::channel();
        self.jobs
            .lock()
            .unwrap()
            .send(Box::new(move |app: &mut XmasApp| {
                let _ = tx.send(f(app));
            }))
            .map_err(|_| "The desktop app is closing".to_string())?;
        self.ctx.request_repaint();
        rx.recv_timeout(Duration::from_secs(20))
            .map_err(|_| "The desktop app did not respond in time".to_string())
    }

    fn note(&self, what: &str) {
        let mut log = self.log.lock().unwrap();
        let stamp = chrono_like_now();
        log.push(format!("{stamp}  {what}"));
        let excess = log.len().saturating_sub(100);
        log.drain(..excess);
    }
}

fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
}

impl Host for GuiHost {
    fn kind(&self) -> &'static str {
        "desktop app"
    }

    fn project(&self) -> Project {
        self.snapshot.lock().unwrap().clone()
    }

    fn library(&self) -> Library {
        Library::default()
    }

    fn play_pattern(&self, pattern: Pattern) -> Result<String, String> {
        let what = format!("play '{}'", pattern.name);
        self.run(&what, move |app| app.ai_play(pattern))?
    }

    fn show_colors(&self, name: String, colors: Vec<Rgb>) -> Result<String, String> {
        self.run("set colours", move |app| app.ai_show(name, colors))?
    }

    fn stop(&self, release: bool) -> Result<String, String> {
        self.run(if release { "stop (release)" } else { "stop" }, move |app| app.ai_stop(release))?
    }

    fn set_brightness(&self, brightness: f32) -> Result<String, String> {
        self.run(&format!("brightness {:.0}%", brightness * 100.0), move |app| app.ai_brightness(brightness))?
    }

    fn status(&self) -> Value {
        self.run("status", |app| app.ai_status()).unwrap_or_else(|e| serde_json::json!({"error": e}))
    }

    fn pattern_saved(&self, pattern: &Pattern) {
        let name = pattern.name.clone();
        let _ = self.run(&format!("saved '{name}'"), |app| app.reload_library());
    }
}

/// The running MCP endpoint of the desktop app. Dropping it stops the server and removes
/// the lock file that `xmastree mcp` uses to find the app.
pub struct McpRuntime {
    pub server: HttpServer,
    pub log: Arc<Mutex<Vec<String>>>,
    lock_path: PathBuf,
}

impl McpRuntime {
    pub fn start(ctx: egui::Context, jobs: Sender<Job>, snapshot: Arc<Mutex<Project>>) -> Result<Self, String> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let host = GuiHost {
            jobs: Mutex::new(jobs),
            ctx,
            snapshot,
            log: log.clone(),
        };
        let server = HttpServer::start(Arc::new(McpServer::new(Arc::new(host))), DEFAULT_PORT..=DEFAULT_PORT + 12)?;
        let lock_path = gui_lock_path();
        if let Some(dir) = lock_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let lock = AppLock {
            port: server.port,
            pid: std::process::id(),
        };
        if let Ok(text) = serde_json::to_string(&lock) {
            let _ = std::fs::write(&lock_path, text);
        }
        Ok(Self { server, log, lock_path })
    }

    pub fn url(&self) -> String {
        self.server.url()
    }
}

impl Drop for McpRuntime {
    fn drop(&mut self) {
        // Only remove the lock if it is still ours (another instance may have replaced it).
        let ours = std::fs::read_to_string(&self.lock_path)
            .ok()
            .and_then(|t| serde_json::from_str::<AppLock>(&t).ok())
            .is_some_and(|l| l.pid == std::process::id());
        if ours {
            let _ = std::fs::remove_file(&self.lock_path);
        }
    }
}
