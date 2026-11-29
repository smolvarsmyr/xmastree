//! Sending frames to the lights. Desktop builds use DDP over UDP or the JSON API (from the
//! core crate); the browser uses `fetch` (JSON API) or a WebSocket (DDP). Simulated
//! controllers write into [`SimLights`], which the virtual camera photographs.

use std::sync::{Arc, Mutex};

use xmastree_core::{Project, Rgb};

pub type SimLights = Arc<Mutex<Vec<Rgb>>>;

#[derive(Clone, Debug, Default)]
pub struct LinkInfo {
    pub name: String,
    pub protocol: String,
    pub frames: u64,
    pub error: Option<String>,
}

pub struct Output {
    #[cfg(not(target_arch = "wasm32"))]
    inner: xmastree_core::net::LightOutput,
    #[cfg(target_arch = "wasm32")]
    inner: crate::web_output::WebOutput,
}

impl Output {
    pub fn new(project: &Project, sim: SimLights) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            inner: xmastree_core::net::LightOutput::new(project, Some(sim)),
            #[cfg(target_arch = "wasm32")]
            inner: crate::web_output::WebOutput::new(project, sim),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn send(&mut self, colors: &[Rgb]) -> u64 {
        self.inner.send(colors)
    }

    pub fn applied(&self, generation: u64) -> bool {
        self.inner.applied(generation)
    }

    pub fn keepalive(&mut self) {
        self.inner.keepalive();
    }

    pub fn blackout(&mut self) {
        self.inner.blackout();
    }

    pub fn release(&mut self) {
        self.inner.release();
    }

    pub fn set_brightness(&mut self, b: f32) {
        self.inner.set_brightness(b);
    }

    pub fn status(&self) -> Vec<LinkInfo> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.inner
                .status()
                .into_iter()
                .map(|s| LinkInfo {
                    name: s.name,
                    protocol: s.protocol,
                    frames: s.frames,
                    error: s.error,
                })
                .collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.status()
        }
    }
}

/// Result of asking a WLED controller for its info, filled in asynchronously.
pub type InfoSlot = Arc<Mutex<Option<Result<xmastree_core::wled::WledInfo, String>>>>;

/// Query `/json/info` without blocking the UI.
pub fn fetch_info(host: String, slot: InfoSlot, ctx: egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let r = xmastree_core::net::fetch_info(&host);
        *slot.lock().unwrap() = Some(r);
        ctx.request_repaint();
    });
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::web_output::fetch_info(&host).await;
        *slot.lock().unwrap() = Some(r);
        ctx.request_repaint();
    });
}

/// Fire-and-forget JSON state update (identify, release).
pub fn post_state(host: String, body: String) {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let _ = xmastree_core::net::post_state(&host, &body);
    });
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let url = format!("http://{}/json/state", xmastree_core::wled::clean_host(&host));
        let _ = crate::web_output::post_json(&url, &body).await;
    });
}

pub type TextSlot = Arc<Mutex<Option<Result<String, String>>>>;

/// Read a file from a WLED controller (e.g. `/presets.json`) without blocking the UI.
pub fn fetch_text(host: String, path: &'static str, slot: TextSlot, ctx: egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let r = xmastree_core::net::fetch_text(&host, path);
        *slot.lock().unwrap() = Some(r);
        ctx.request_repaint();
    });
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::web_output::fetch_text(&host, path).await;
        *slot.lock().unwrap() = Some(r);
        ctx.request_repaint();
    });
}
