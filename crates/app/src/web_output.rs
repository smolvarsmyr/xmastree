//! Browser transport to WLED: the JSON API through `fetch`, or DDP packets over WLED's
//! WebSocket. Pages served over HTTPS can only reach `http://` devices in browsers with
//! Local Network Access (Chrome 142+), and only by IP address or `.local` name.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{BinaryType, Headers, Request, RequestInit, RequestMode, Response, WebSocket};
use xmastree_core::wled::{WledInfo, clean_host, json_frame_bodies, json_power_on, json_release, ws_ddp_messages};
use xmastree_core::{Project, Protocol, Rgb};

use crate::output::{LinkInfo, SimLights};

fn js_err(e: JsValue) -> String {
    e.as_string()
        .or_else(|| js_sys::Reflect::get(&e, &"message".into()).ok().and_then(|m| m.as_string()))
        .unwrap_or_else(|| format!("{e:?}"))
}

fn explain(err: String) -> String {
    let https = web_sys::window()
        .and_then(|w| w.location().protocol().ok())
        .is_some_and(|p| p == "https:");
    if https && (err.contains("Failed to fetch") || err.contains("NetworkError") || err.contains("Load failed")) {
        format!(
            "{err}. This page is served over HTTPS; the browser may block plain-HTTP requests to WLED. \
             Use the controller's IP address or .local name in Chrome 142+ (allow local network access), \
             or use the desktop app."
        )
    } else {
        err
    }
}

pub async fn post_json(url: &str, body: &str) -> Result<(), String> {
    let opts = RequestInit::new();
    opts.set_method("POST");
    opts.set_mode(RequestMode::Cors);
    opts.set_body(&JsValue::from_str(body));
    let headers = Headers::new().map_err(js_err)?;
    headers.set("Content-Type", "application/json").map_err(js_err)?;
    opts.set_headers(&headers);
    let req = Request::new_with_str_and_init(url, &opts).map_err(js_err)?;
    let window = web_sys::window().ok_or("no window")?;
    let resp = JsFuture::from(window.fetch_with_request(&req)).await.map_err(|e| explain(js_err(e)))?;
    let resp: Response = resp.dyn_into().map_err(js_err)?;
    if !resp.ok() {
        return Err(format!("WLED answered HTTP {}", resp.status()));
    }
    Ok(())
}

/// A request to the xmastree Home Assistant app (returns the response body).
pub async fn app_request(method: &str, url: &str, token: &str, body: Option<&str>) -> Result<String, String> {
    let opts = RequestInit::new();
    opts.set_method(method);
    opts.set_mode(RequestMode::Cors);
    if let Some(b) = body {
        opts.set_body(&JsValue::from_str(b));
    }
    let headers = Headers::new().map_err(js_err)?;
    if !token.is_empty() {
        headers.set("Authorization", &format!("Bearer {token}")).map_err(js_err)?;
    }
    opts.set_headers(&headers);
    let req = Request::new_with_str_and_init(url, &opts).map_err(js_err)?;
    let window = web_sys::window().ok_or("no window")?;
    let resp = JsFuture::from(window.fetch_with_request(&req)).await.map_err(|e| explain(js_err(e)))?;
    let resp: Response = resp.dyn_into().map_err(js_err)?;
    let text = JsFuture::from(resp.text().map_err(js_err)?).await.map_err(js_err)?.as_string().unwrap_or_default();
    match resp.status() {
        200..=299 => Ok(text),
        401 => Err("The app wants an access token (or the token is wrong)".into()),
        code => Err(serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
            .unwrap_or_else(|| format!("The app answered HTTP {code}"))),
    }
}

/// Read a file served by WLED; a missing file reads as empty.
pub async fn fetch_text(host: &str, path: &str) -> Result<String, String> {
    let url = format!("http://{}{}", clean_host(host), path);
    let window = web_sys::window().ok_or("no window")?;
    let resp = JsFuture::from(window.fetch_with_str(&url)).await.map_err(|e| explain(js_err(e)))?;
    let resp: Response = resp.dyn_into().map_err(js_err)?;
    if resp.status() == 404 {
        return Ok(String::new());
    }
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let text = JsFuture::from(resp.text().map_err(js_err)?).await.map_err(js_err)?;
    Ok(text.as_string().unwrap_or_default())
}

pub async fn fetch_info(host: &str) -> Result<WledInfo, String> {
    let url = format!("http://{}/json/info", clean_host(host));
    let window = web_sys::window().ok_or("no window")?;
    let resp = JsFuture::from(window.fetch_with_str(&url)).await.map_err(|e| explain(js_err(e)))?;
    let resp: Response = resp.dyn_into().map_err(js_err)?;
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let text = JsFuture::from(resp.text().map_err(js_err)?).await.map_err(js_err)?;
    WledInfo::parse(&text.as_string().unwrap_or_default())
}

#[derive(Default)]
struct JsonState {
    pending: Option<(u64, Vec<Rgb>)>,
    busy: bool,
    powered: bool,
    applied: u64,
    error: Option<String>,
}

async fn json_loop(url: String, st: Rc<RefCell<JsonState>>) {
    loop {
        let job = {
            let mut s = st.borrow_mut();
            match s.pending.take() {
                Some(j) => j,
                None => {
                    s.busy = false;
                    return;
                }
            }
        };
        let mut result = Ok(());
        if !st.borrow().powered {
            result = post_json(&url, &json_power_on(None)).await;
            st.borrow_mut().powered = result.is_ok();
        }
        if result.is_ok() {
            for body in json_frame_bodies(&job.1) {
                result = post_json(&url, &body).await;
                if result.is_err() {
                    break;
                }
            }
        }
        let mut s = st.borrow_mut();
        match result {
            Ok(()) => {
                s.applied = job.0;
                s.error = None;
            }
            Err(e) => {
                s.powered = false;
                s.error = Some(e);
                // Drop this frame; the next one (or the keepalive) will retry.
                s.busy = false;
                return;
            }
        }
    }
}

struct WsState {
    url: String,
    socket: Option<WebSocket>,
    open: bool,
    error: Option<String>,
    seq: u8,
    retry_at: f64,
}

fn now_s() -> f64 {
    js_sys::Date::now() / 1000.0
}

fn ws_connect(st: &Rc<RefCell<WsState>>) {
    let url = st.borrow().url.clone();
    let ws = match WebSocket::new(&url) {
        Ok(ws) => ws,
        Err(e) => {
            let mut s = st.borrow_mut();
            s.error = Some(explain(js_err(e)));
            s.retry_at = now_s() + 3.0;
            return;
        }
    };
    ws.set_binary_type(BinaryType::Arraybuffer);
    let s1 = st.clone();
    let onopen = Closure::<dyn FnMut(JsValue)>::new(move |_| {
        let mut s = s1.borrow_mut();
        s.open = true;
        s.error = None;
    });
    let s2 = st.clone();
    let onclose = Closure::<dyn FnMut(JsValue)>::new(move |_| {
        let mut s = s2.borrow_mut();
        s.open = false;
        s.socket = None;
        if s.error.is_none() {
            s.error = Some("WebSocket closed (does this WLED version accept DDP over WebSocket?)".into());
        }
        s.retry_at = now_s() + 3.0;
    });
    let s3 = st.clone();
    let onerror = Closure::<dyn FnMut(JsValue)>::new(move |_| {
        s3.borrow_mut().error = Some(explain("WebSocket error".into()));
    });
    ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));
    ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));
    ws.set_onerror(Some(onerror.as_ref().unchecked_ref()));
    onopen.forget();
    onclose.forget();
    onerror.forget();
    st.borrow_mut().socket = Some(ws);
}

enum Kind {
    Json { url: String, state: Rc<RefCell<JsonState>>, submitted: u64 },
    Ws(Rc<RefCell<WsState>>),
    Sim,
}

struct Link {
    name: String,
    host: String,
    range: Range<usize>,
    kind: Kind,
    last: Vec<Rgb>,
    last_send: f64,
    frames: u64,
}

pub struct WebOutput {
    links: Vec<Link>,
    sim: SimLights,
    brightness: f32,
    generation: u64,
}

impl WebOutput {
    pub fn new(project: &Project, sim: SimLights) -> Self {
        let mut links = Vec::new();
        for (idx, range) in project.controller_ranges() {
            let c = &project.controllers[idx];
            let host = clean_host(&c.host);
            let kind = if c.simulated {
                Kind::Sim
            } else if c.protocol == Protocol::Ws {
                let st = Rc::new(RefCell::new(WsState {
                    url: format!("ws://{host}/ws"),
                    socket: None,
                    open: false,
                    error: None,
                    seq: 0,
                    retry_at: 0.0,
                }));
                ws_connect(&st);
                Kind::Ws(st)
            } else {
                // Browsers cannot send UDP, so DDP and Auto use the JSON API.
                Kind::Json {
                    url: format!("http://{host}/json/state"),
                    state: Rc::new(RefCell::new(JsonState::default())),
                    submitted: 0,
                }
            };
            links.push(Link {
                name: c.display_name().to_string(),
                host,
                range,
                kind,
                last: Vec::new(),
                last_send: 0.0,
                frames: 0,
            });
        }
        Self {
            links,
            sim,
            brightness: 1.0,
            generation: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn set_brightness(&mut self, b: f32) {
        self.brightness = b.clamp(0.0, 1.0);
    }

    pub fn send(&mut self, colors: &[Rgb]) -> u64 {
        self.generation += 1;
        let generation = self.generation;
        let b = self.brightness;
        let now = now_s();
        for link in &mut self.links {
            let slice: Vec<Rgb> = link
                .range
                .clone()
                .map(|i| {
                    let c = colors.get(i).copied().unwrap_or_default();
                    if b < 1.0 { c.scaled(b) } else { c }
                })
                .collect();
            let changed = slice != link.last;
            let stale = now - link.last_send > 1.0;
            match &mut link.kind {
                Kind::Json { url, state, submitted } => {
                    if changed || link.frames == 0 {
                        *submitted = generation;
                        let start = {
                            let mut s = state.borrow_mut();
                            s.pending = Some((generation, slice.clone()));
                            !std::mem::replace(&mut s.busy, true)
                        };
                        if start {
                            wasm_bindgen_futures::spawn_local(json_loop(url.clone(), state.clone()));
                        }
                        link.frames += 1;
                        link.last_send = now;
                    }
                }
                Kind::Ws(st) => {
                    if changed || stale {
                        let reconnect = {
                            let s = st.borrow();
                            s.socket.is_none() && now >= s.retry_at
                        };
                        if reconnect {
                            ws_connect(st);
                        }
                        let mut s = st.borrow_mut();
                        if s.open {
                            s.seq = s.seq % 15 + 1;
                            let seq = s.seq;
                            if let Some(ws) = &s.socket {
                                for m in ws_ddp_messages(&slice, seq) {
                                    let _ = ws.send_with_u8_array(&m);
                                }
                            }
                            link.frames += 1;
                            link.last_send = now;
                        }
                    }
                }
                Kind::Sim => {
                    let mut s = self.sim.lock().unwrap();
                    if s.len() < link.range.end {
                        s.resize(link.range.end, Rgb::BLACK);
                    }
                    s[link.range.clone()].copy_from_slice(&slice);
                    link.frames += 1;
                    link.last_send = now;
                }
            }
            link.last = slice;
        }
        generation
    }

    pub fn applied(&self, generation: u64) -> bool {
        generation <= self.generation
            && self.links.iter().all(|l| match &l.kind {
                Kind::Json { state, submitted, .. } => state.borrow().applied >= *submitted,
                Kind::Ws(st) => st.borrow().open,
                Kind::Sim => true,
            })
    }

    pub fn keepalive(&mut self) {
        let now = now_s();
        for link in &mut self.links {
            if let Kind::Ws(st) = &link.kind {
                if !link.last.is_empty() && now - link.last_send > 1.0 {
                    let mut s = st.borrow_mut();
                    if s.open {
                        s.seq = s.seq % 15 + 1;
                        let seq = s.seq;
                        if let Some(ws) = &s.socket {
                            for m in ws_ddp_messages(&link.last, seq) {
                                let _ = ws.send_with_u8_array(&m);
                            }
                        }
                        link.last_send = now;
                    }
                }
            }
        }
    }

    pub fn blackout(&mut self) {
        let n = self.links.iter().map(|l| l.range.end).max().unwrap_or(0);
        self.send(&vec![Rgb::BLACK; n]);
    }

    pub fn release(&mut self) {
        for link in &mut self.links {
            link.last.clear();
            if !matches!(link.kind, Kind::Sim) {
                crate::output::post_state(link.host.clone(), json_release());
            }
        }
    }

    pub fn status(&self) -> Vec<LinkInfo> {
        self.links
            .iter()
            .map(|l| {
                let (protocol, error) = match &l.kind {
                    Kind::Json { state, .. } => ("JSON/HTTP", state.borrow().error.clone()),
                    Kind::Ws(st) => {
                        let s = st.borrow();
                        ("WebSocket DDP", if s.open { None } else { s.error.clone().or(Some("connecting…".into())) })
                    }
                    Kind::Sim => ("simulator", None),
                };
                LinkInfo {
                    name: l.name.clone(),
                    protocol: protocol.into(),
                    frames: l.frames,
                    error,
                }
            })
            .collect()
    }
}
