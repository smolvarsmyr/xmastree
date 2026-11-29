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

/// One request to the xmastree Home Assistant app: `(method, path, body)`.
pub type AppRequest = (&'static str, String, Option<String>);

/// Send requests to the xmastree Home Assistant app one after another. The slot receives
/// the last response body, or the first error.
pub fn app_requests(base: String, token: String, requests: Vec<AppRequest>, slot: TextSlot, ctx: egui::Context) {
    let base = base.trim().trim_end_matches('/').to_string();
    let base = if base.starts_with("http://") || base.starts_with("https://") { base } else { format!("http://{base}") };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        // Read error bodies too: the app explains what went wrong (e.g. a pattern error).
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .http_status_as_error(false)
            .build()
            .into();
        let mut result = Ok(String::new());
        for (method, path, body) in requests {
            let url = format!("{base}{path}");
            let auth = format!("Bearer {}", token.trim());
            let r = match (method, body) {
                ("GET", _) => agent.get(&url).header("Authorization", &auth).call(),
                ("DELETE", _) => agent.delete(&url).header("Authorization", &auth).call(),
                ("PUT", Some(b)) => agent.put(&url).header("Authorization", &auth).send(b),
                (_, b) => agent.post(&url).header("Authorization", &auth).send(b.unwrap_or_default()),
            };
            result = match r {
                Ok(mut resp) => {
                    let code = resp.status().as_u16();
                    let text = resp.body_mut().read_to_string().unwrap_or_default();
                    match code {
                        200..=299 => Ok(text),
                        401 => Err("The app wants an access token (or the token is wrong)".into()),
                        _ => Err(serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
                            .unwrap_or_else(|| format!("The app answered HTTP {code}"))),
                    }
                }
                Err(e) => Err(format!("Could not reach {base}: {e}")),
            };
            if result.is_err() {
                break;
            }
        }
        *slot.lock().unwrap() = Some(result);
        ctx.request_repaint();
    });
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(async move {
        let mut result = Ok(String::new());
        for (method, path, body) in requests {
            result = crate::web_output::app_request(method, &format!("{base}{path}"), token.trim(), body.as_deref()).await;
            if result.is_err() {
                break;
            }
        }
        *slot.lock().unwrap() = Some(result);
        ctx.request_repaint();
    });
}
