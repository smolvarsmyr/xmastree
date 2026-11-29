//! A Model Context Protocol server that lets AI assistants design and play light patterns on
//! the tree.
//!
//! Transports:
//! * **stdio** ([`run_stdio`]) — for Claude Desktop, Claude Code and other MCP clients that
//!   launch `xmastree mcp`. If the desktop app is running, tool calls are forwarded to it so
//!   that patterns appear live in its 3D view; otherwise they run headless in this process.
//! * **Streamable HTTP** ([`HttpServer`]) — `POST http://127.0.0.1:<port>/mcp`, served by the
//!   desktop app. Only accepts requests from the local machine.

pub mod cli;
pub mod host;
pub mod service;
pub mod tools;

use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use xmastree_core::pattern::GUIDE;

pub use host::{HeadlessHost, Host};

/// Protocol revisions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_PORT: u16 = 7878;

const INSTRUCTIONS: &str = "This server controls a Christmas tree of addressable LEDs (WLED controllers) whose 3D \
positions were measured with a camera. To make a light show: (1) read get_pattern_guide once to learn the pattern \
language (Rhai scripts defining fn pixel(led, t) and/or fn frame(t, dt)); (2) call get_tree_info to learn the tree's \
size; (3) write a pattern and check it with preview_pattern, looking at the returned images and fixing any errors; \
(4) call play_pattern to show it on the tree (save=true keeps it in the user's library). Use stop to turn the lights \
off or hand them back to WLED.";

pub struct McpServer {
    host: Arc<dyn Host>,
}

type RpcResult = Result<Value, (i64, String)>;

impl McpServer {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Self { host }
    }

    pub fn host(&self) -> &Arc<dyn Host> {
        &self.host
    }

    /// Handle one JSON-RPC message (or batch). Returns the response text, if any.
    pub fn handle(&self, text: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                return Some(
                    json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}})
                        .to_string(),
                );
            }
        };
        match msg {
            Value::Array(items) => {
                let out: Vec<Value> = items.iter().filter_map(|m| self.handle_value(m)).collect();
                (!out.is_empty()).then(|| Value::Array(out).to_string())
            }
            other => self.handle_value(&other).map(|v| v.to_string()),
        }
    }

    fn handle_value(&self, msg: &Value) -> Option<Value> {
        let method = msg.get("method").and_then(Value::as_str)?;
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = self.dispatch(method, &params);
        let id = id?; // notifications get no response
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        })
    }

    fn dispatch(&self, method: &str, params: &Value) -> RpcResult {
        match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
                let version = if PROTOCOL_VERSIONS.contains(&requested) { requested } else { PROTOCOL_VERSIONS[0] };
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": {"listChanged": false},
                        "resources": {"listChanged": false, "subscribe": false}
                    },
                    "serverInfo": {"name": "xmastree", "title": "Xmas tree lights", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools::definitions()})),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).ok_or((-32602, "missing tool name".to_string()))?;
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if !tools::definitions().iter().any(|t| t["name"] == name) {
                    return Err((-32602, format!("Unknown tool: {name}")));
                }
                Ok(tools::call(self.host.as_ref(), name, &args).to_json())
            }
            "resources/list" => Ok(json!({"resources": [
                {"uri": "xmastree://guide", "name": "Pattern scripting guide", "mimeType": "text/markdown",
                 "description": "How to write light patterns for the tree."},
                {"uri": "xmastree://tree", "name": "Tree layout", "mimeType": "application/yaml",
                 "description": "Controllers and the 3D position of every LED."}
            ]})),
            "resources/templates/list" => Ok(json!({"resourceTemplates": []})),
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
                let (mime, text) = match uri {
                    "xmastree://guide" => ("text/markdown", GUIDE.to_string()),
                    "xmastree://tree" => ("application/yaml", self.host.project().to_yaml()),
                    _ => return Err((-32002, format!("Resource not found: {uri}"))),
                };
                Ok(json!({"contents": [{"uri": uri, "mimeType": mime, "text": text}]}))
            }
            "prompts/list" => Ok(json!({"prompts": []})),
            m if m.starts_with("notifications/") => Ok(json!({})),
            other => Err((-32601, format!("Method not found: {other}"))),
        }
    }
}

/// Forwards tool calls from a stdio server to the running desktop app.
pub struct Bridge {
    lock_path: PathBuf,
    agent: ureq::Agent,
    cache: Mutex<(Option<Instant>, Option<u16>)>,
}

/// Contents of the lock file the desktop app writes while its MCP endpoint is up.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct AppLock {
    pub port: u16,
    pub pid: u32,
}

impl Default for Bridge {
    fn default() -> Self {
        Self::new(xmastree_core::library::gui_lock_path())
    }
}

impl Bridge {
    pub fn new(lock_path: PathBuf) -> Self {
        Self {
            lock_path,
            agent: xmastree_core::net::http_agent(Duration::from_secs(60)),
            cache: Mutex::new((None, None)),
        }
    }

    /// Port of the running desktop app, if it answers.
    pub fn app_port(&self) -> Option<u16> {
        let mut cache = self.cache.lock().unwrap();
        if let (Some(at), port) = *cache {
            if at.elapsed() < Duration::from_secs(2) {
                return port;
            }
        }
        let port = std::fs::read_to_string(&self.lock_path)
            .ok()
            .and_then(|t| serde_json::from_str::<AppLock>(&t).ok())
            .map(|l| l.port)
            .filter(|p| {
                let probe = xmastree_core::net::http_agent(Duration::from_millis(400));
                probe
                    .get(format!("http://127.0.0.1:{p}/health"))
                    .call()
                    .ok()
                    .and_then(|mut r| r.body_mut().read_to_string().ok())
                    .is_some_and(|b| b.contains("xmastree"))
            });
        *cache = (Some(Instant::now()), port);
        port
    }

    /// Send a raw JSON-RPC message to the app; `None` if it is not reachable.
    pub fn forward(&self, body: &str) -> Option<String> {
        let port = self.app_port()?;
        let result = self
            .agent
            .post(format!("http://127.0.0.1:{port}/mcp"))
            .content_type("application/json")
            .header("Accept", "application/json, text/event-stream")
            .send(body);
        match result {
            Ok(mut r) => r.body_mut().read_to_string().ok(),
            Err(e) => {
                log::warn!("forwarding to the desktop app failed: {e}");
                *self.cache.lock().unwrap() = (None, None);
                None
            }
        }
    }
}

/// Serve MCP over stdin/stdout until stdin closes. Tool calls go to the desktop app when
/// `bridge` finds it running, otherwise to `server`'s host.
pub fn run_stdio(server: McpServer, bridge: Option<Bridge>, headless: Option<Arc<HeadlessHost>>) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let is_tool_call = serde_json::from_str::<Value>(&line)
            .ok()
            .is_some_and(|v| v.get("method").and_then(Value::as_str) == Some("tools/call"));
        let mut response = None;
        if is_tool_call {
            if let Some(b) = &bridge {
                if let Some(r) = b.forward(&line) {
                    if let Some(h) = &headless {
                        h.stop_local();
                    }
                    response = Some(r);
                }
            }
        }
        let response = response.or_else(|| server.handle(&line));
        if let Some(r) = response {
            stdout.write_all(r.as_bytes())?;
            stdout.write_all(b"\n")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

/// The Streamable HTTP endpoint (JSON responses, no server-sent events).
pub struct HttpServer {
    pub port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn local_origin(origin: &str) -> bool {
    let o = origin.trim();
    o == "null"
        || ["http://localhost", "http://127.0.0.1", "http://[::1]", "https://localhost", "https://127.0.0.1"]
            .iter()
            .any(|p| o == *p || o.starts_with(&format!("{p}:")))
}

impl HttpServer {
    /// Bind to the first free port in `ports` on 127.0.0.1.
    pub fn start(server: Arc<McpServer>, ports: std::ops::RangeInclusive<u16>) -> Result<Self, String> {
        let mut last_err = String::new();
        for port in ports {
            match tiny_http::Server::http(("127.0.0.1", port)) {
                Ok(http) => {
                    let stop = Arc::new(AtomicBool::new(false));
                    let st = stop.clone();
                    let thread = std::thread::Builder::new()
                        .name("xmastree-mcp-http".into())
                        .spawn(move || serve(http, server, st))
                        .map_err(|e| e.to_string())?;
                    return Ok(Self { port, stop, thread: Some(thread) });
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(format!("Could not start the MCP server: {last_err}"))
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn header(req: &tiny_http::Request, name: &str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}

fn respond(req: tiny_http::Request, status: u16, body: String, content_type: &str) {
    let mut resp = tiny_http::Response::from_string(body).with_status_code(status);
    if let Ok(h) = tiny_http::Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()) {
        resp = resp.with_header(h);
    }
    let _ = req.respond(resp);
}

fn serve(http: tiny_http::Server, server: Arc<McpServer>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        let req = match http.recv_timeout(Duration::from_millis(200)) {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(_) => break,
        };
        let server = server.clone();
        std::thread::spawn(move || handle_http(req, &server));
    }
}

fn handle_http(mut req: tiny_http::Request, server: &McpServer) {
    // Browsers attach Origin to cross-site requests: refuse anything not from this machine
    // (protects against DNS rebinding and drive-by web pages).
    if let Some(origin) = header(&req, "Origin") {
        if !local_origin(&origin) {
            return respond(req, 403, "Forbidden origin".into(), "text/plain");
        }
    }
    let path = req.url().split('?').next().unwrap_or("").to_string();
    match (req.method(), path.as_str()) {
        (tiny_http::Method::Get, "/health") => {
            respond(req, 200, json!({"app": "xmastree", "mcp": "/mcp"}).to_string(), "application/json")
        }
        (tiny_http::Method::Post, "/mcp") => {
            let is_json = header(&req, "Content-Type").is_some_and(|c| c.to_ascii_lowercase().contains("application/json"));
            if !is_json {
                return respond(req, 415, "Content-Type must be application/json".into(), "text/plain");
            }
            let mut body = String::new();
            if req.as_reader().take(8 * 1024 * 1024).read_to_string(&mut body).is_err() {
                return respond(req, 400, "Bad request body".into(), "text/plain");
            }
            match server.handle(&body) {
                Some(r) => respond(req, 200, r, "application/json"),
                None => respond(req, 202, String::new(), "text/plain"),
            }
        }
        (_, "/mcp") => respond(req, 405, "Method not allowed".into(), "text/plain"),
        _ => respond(req, 404, "Not found".into(), "text/plain"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use xmastree_core::Rgb;
    use xmastree_core::library::Library;

    fn server() -> (McpServer, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("xmastree-mcp-test-{}-{}", std::process::id(), rand_suffix()));
        let host = HeadlessHost::new(Some(dir.join("tree.yaml")), Some(Library::open(dir.join("patterns"))));
        (McpServer::new(Arc::new(host)), dir)
    }

    fn rand_suffix() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
    }

    fn call(s: &McpServer, id: i64, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        serde_json::from_str(&s.handle(&msg).unwrap()).unwrap()
    }

    fn tool(s: &McpServer, name: &str, args: Value) -> Value {
        call(s, 9, "tools/call", json!({"name": name, "arguments": args}))["result"].clone()
    }

    #[test]
    fn handshake_and_listing() {
        let (s, dir) = server();
        let r = call(&s, 1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert!(s.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        let tools = call(&s, 2, "tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"preview_pattern") && names.contains(&"play_pattern"));
        let unknown = call(&s, 3, "bogus/method", json!({}));
        assert_eq!(unknown["error"]["code"], -32601);
        let guide = call(&s, 4, "resources/read", json!({"uri": "xmastree://guide"}));
        assert!(guide["result"]["contents"][0]["text"].as_str().unwrap().contains("fn pixel"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_returns_image_and_errors() {
        let (s, dir) = server();
        let ok = tool(&s, "preview_pattern", json!({"code": "fn pixel(led, t) { hsv(led.h + t, 1.0, 1.0) }", "times": [0, 0.5]}));
        assert_eq!(ok["isError"], false);
        assert_eq!(ok["content"][1]["type"], "image");
        assert!(ok["content"][0]["text"].as_str().unwrap().contains("500 of 500 LEDs lit"));
        let bad = tool(&s, "preview_pattern", json!({"code": "fn pixel(led, t) {\n  let x = 1\n  hsv(x\n}"}));
        assert_eq!(bad["isError"], true);
        let msg = bad["content"][0]["text"].as_str().unwrap();
        assert!(msg.contains("line") && msg.contains(" | "), "{msg}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_list_get_and_play() {
        let (s, dir) = server();
        let code = "// description: test\nfn pixel(led, t) { RED }";
        let r = tool(&s, "save_pattern", json!({"name": "Red Alert", "code": code}));
        assert_eq!(r["isError"], false, "{r}");
        let list = tool(&s, "list_patterns", json!({}));
        assert!(list["content"][0]["text"].as_str().unwrap().contains("Red Alert: test"));
        let src = tool(&s, "get_pattern", json!({"name": "red alert"}));
        assert!(src["content"][0]["text"].as_str().unwrap().contains("fn pixel"));
        let play = tool(&s, "play_pattern", json!({"name": "Red Alert"}));
        assert_eq!(play["isError"], false, "{play}");
        let status = tool(&s, "get_status", json!({}));
        assert!(status["content"][0]["text"].as_str().unwrap().contains("Red Alert"));
        let leds = tool(&s, "set_leds", json!({"all": "warm white", "ranges": [{"from": 0, "to": 9, "color": [255, 0, 0]}]}));
        assert_eq!(leds["isError"], false, "{leds}");
        let stop = tool(&s, "stop", json!({"mode": "release"}));
        assert_eq!(stop["isError"], false);
        let csv_path = dir.join("out.csv");
        let exp = tool(&s, "export_csv", json!({"name": "Red Alert", "seconds": 1, "fps": 10, "path": csv_path.to_string_lossy()}));
        assert_eq!(exp["isError"], false, "{exp}");
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert_eq!(csv.lines().count(), 11);
        assert!(csv.lines().nth(1).unwrap().starts_with("0,255,0,0,255,0,0"));
        let _ = Rgb::BLACK;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn http_endpoint_and_origin_check() {
        let (s, dir) = server();
        let http = HttpServer::start(Arc::new(s), 47811..=47830).unwrap();
        let agent = xmastree_core::net::http_agent(Duration::from_secs(5));
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
        let mut r = agent.post(http.url()).content_type("application/json").send(&body).unwrap();
        let text = r.body_mut().read_to_string().unwrap();
        assert!(text.contains("\"result\""), "{text}");
        let forbidden = agent
            .post(http.url())
            .content_type("application/json")
            .header("Origin", "https://evil.example")
            .send(&body);
        assert!(forbidden.is_err());
        // The bridge finds the app through the lock file.
        let lock = dir.join("app.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&lock, serde_json::to_string(&AppLock { port: http.port, pid: 1 }).unwrap()).unwrap();
        let bridge = Bridge::new(lock);
        assert_eq!(bridge.app_port(), Some(http.port));
        let fwd = bridge.forward(&json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "get_tree_info", "arguments": {}}}).to_string()).unwrap();
        assert!(fwd.contains("led_count"));
        drop(http);
        let _ = std::fs::remove_dir_all(dir);
    }
}
