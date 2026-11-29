//! Camera sources for scanning: the built-in simulator everywhere, webcams and network
//! (phone) cameras on desktop, and `getUserMedia` in the browser.

#[cfg(not(target_arch = "wasm32"))]
pub mod ipcam;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;
#[cfg(target_arch = "wasm32")]
pub mod web;

use serde::{Deserialize, Serialize};
use xmastree_core::calib::sim::VirtualTree;

use crate::output::SimLights;

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    /// Seconds on the app clock when the frame was captured.
    pub time: f64,
}

pub trait CameraSource {
    /// The newest frame since the previous call, if any.
    fn poll(&mut self, now: f64) -> Option<Frame>;
    fn status(&self) -> String;
    /// Simulated cameras photograph the virtual tree from the current scan angle.
    fn set_view_angle(&mut self, _deg: f32) {}
}

/// Which camera the user picked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CameraChoice {
    Simulated,
    /// A local camera (index on desktop, device id in the browser; `None` = default/back camera).
    Device { id: Option<String>, name: String },
    /// JPEG snapshot or MJPEG stream URL, e.g. from a phone running an IP-camera app.
    Network { url: String },
}

impl Default for CameraChoice {
    fn default() -> Self {
        CameraChoice::Device { id: None, name: "Default camera".into() }
    }
}

impl CameraChoice {
    pub fn label(&self) -> String {
        match self {
            CameraChoice::Simulated => "Simulated tree (demo)".into(),
            CameraChoice::Device { name, .. } => name.clone(),
            CameraChoice::Network { url } => format!("Network camera {url}"),
        }
    }
}

/// Available local cameras as `(id, name)`.
pub fn list_devices() -> Vec<(String, String)> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        native::list_devices()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::known_devices()
    }
}

pub fn open(choice: &CameraChoice, sim_tree: &std::rc::Rc<VirtualTree>, lights: &SimLights, ctx: &egui::Context) -> Box<dyn CameraSource> {
    match choice {
        CameraChoice::Simulated => Box::new(SimCamera::new(sim_tree.clone(), lights.clone())),
        #[cfg(not(target_arch = "wasm32"))]
        CameraChoice::Device { id, .. } => Box::new(native::NativeCamera::open(
            id.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0),
            ctx.clone(),
        )),
        #[cfg(not(target_arch = "wasm32"))]
        CameraChoice::Network { url } => Box::new(ipcam::NetworkCamera::open(url.clone(), ctx.clone())),
        #[cfg(target_arch = "wasm32")]
        CameraChoice::Device { id, .. } => Box::new(web::WebCamera::open(id.clone(), ctx.clone())),
        #[cfg(target_arch = "wasm32")]
        CameraChoice::Network { .. } => Box::new(Unavailable(
            "Network cameras are only supported in the desktop app; in the browser use this device's camera.".into(),
        )),
    }
}

#[cfg(target_arch = "wasm32")]
pub struct Unavailable(pub String);

#[cfg(target_arch = "wasm32")]
impl CameraSource for Unavailable {
    fn poll(&mut self, _now: f64) -> Option<Frame> {
        None
    }
    fn status(&self) -> String {
        self.0.clone()
    }
}

/// Photographs the virtual tree, lit according to the simulated controller.
pub struct SimCamera {
    tree: std::rc::Rc<VirtualTree>,
    lights: SimLights,
    angle: f32,
    last: f64,
    frame_no: u64,
    /// Light states with the time they were seen, to model camera latency.
    history: std::collections::VecDeque<(f64, Vec<xmastree_core::Rgb>)>,
}

impl SimCamera {
    pub fn new(tree: std::rc::Rc<VirtualTree>, lights: SimLights) -> Self {
        Self {
            tree,
            lights,
            angle: 0.0,
            last: -1.0,
            frame_no: 0,
            history: Default::default(),
        }
    }
}

const SIM_LATENCY: f64 = 0.12;

impl CameraSource for SimCamera {
    fn poll(&mut self, now: f64) -> Option<Frame> {
        let lit = self.lights.lock().unwrap().clone();
        if self.history.back().is_none_or(|(_, l)| *l != lit) {
            self.history.push_back((now, lit));
        }
        if now - self.last < 1.0 / 15.0 {
            return None;
        }
        self.last = now;
        // The camera shows the lights as they were SIM_LATENCY seconds ago.
        while self.history.len() > 1 && self.history[1].0 <= now - SIM_LATENCY {
            self.history.pop_front();
        }
        let shown = self.history.front().map(|(_, l)| l.clone()).unwrap_or_default();
        self.frame_no += 1;
        let cam = &self.tree.camera;
        let rgba = self.tree.render_rgba(self.angle, &shown, self.frame_no);
        Some(Frame {
            width: cam.width,
            height: cam.height,
            rgba,
            time: now,
        })
    }

    fn status(&self) -> String {
        format!("Simulated camera, tree turned {:.0}°", self.angle)
    }

    fn set_view_angle(&mut self, deg: f32) {
        self.angle = deg;
    }
}
