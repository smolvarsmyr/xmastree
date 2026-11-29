//! Browser cameras through `getUserMedia` (needs HTTPS or localhost). On phones the back
//! camera is preferred.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Object, Reflect};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, HtmlVideoElement, MediaDeviceInfo, MediaDeviceKind, MediaStream, MediaStreamConstraints};

use super::{CameraSource, Frame};

thread_local! {
    static DEVICES: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

pub fn known_devices() -> Vec<(String, String)> {
    DEVICES.with(|d| d.borrow().clone())
}

/// Ask the browser for the list of cameras (labels are only available after permission).
pub fn refresh_devices(ctx: egui::Context) {
    wasm_bindgen_futures::spawn_local(async move {
        let Some(md) = web_sys::window().and_then(|w| w.navigator().media_devices().ok()) else { return };
        let Ok(promise) = md.enumerate_devices() else { return };
        let Ok(list) = JsFuture::from(promise).await else { return };
        let arr: js_sys::Array = list.unchecked_into();
        let mut out = Vec::new();
        for v in arr.iter() {
            let info: MediaDeviceInfo = v.unchecked_into();
            if info.kind() == MediaDeviceKind::Videoinput {
                let n = out.len() + 1;
                let label = info.label();
                out.push((info.device_id(), if label.is_empty() { format!("Camera {n}") } else { label }));
            }
        }
        DEVICES.with(|d| *d.borrow_mut() = out);
        ctx.request_repaint();
    });
}

fn set(obj: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), value);
}

fn obj1(key: &str, value: JsValue) -> Object {
    let o = Object::new();
    set(&o, key, &value);
    o
}

pub struct WebCamera {
    video: HtmlVideoElement,
    canvas: HtmlCanvasElement,
    ctx2d: Option<CanvasRenderingContext2d>,
    stream: Rc<RefCell<Option<MediaStream>>>,
    status: Rc<RefCell<String>>,
    last: f64,
}

impl WebCamera {
    pub fn open(device_id: Option<String>, ctx: egui::Context) -> Self {
        let doc = web_sys::window().and_then(|w| w.document()).expect("document");
        let video: HtmlVideoElement = doc.create_element("video").expect("video").unchecked_into();
        video.set_autoplay(true);
        video.set_muted(true);
        let _ = video.set_attribute("playsinline", "true");
        let canvas: HtmlCanvasElement = doc.create_element("canvas").expect("canvas").unchecked_into();
        let ctx2d = canvas
            .get_context_with_context_options("2d", &obj1("willReadFrequently", JsValue::TRUE))
            .ok()
            .flatten()
            .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok());
        let stream = Rc::new(RefCell::new(None));
        let status = Rc::new(RefCell::new("Waiting for camera permission…".to_string()));

        let secure = web_sys::window().is_some_and(|w| w.is_secure_context());
        if !secure {
            *status.borrow_mut() =
                "The camera needs a secure page (https:// or http://localhost). Open the app that way to scan.".into();
        } else {
            let (v, st, stat) = (video.clone(), stream.clone(), status.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let video_c = Object::new();
                match &device_id {
                    Some(id) => set(&video_c, "deviceId", &obj1("exact", JsValue::from_str(id))),
                    None => set(&video_c, "facingMode", &obj1("ideal", JsValue::from_str("environment"))),
                }
                set(&video_c, "width", &obj1("ideal", JsValue::from_f64(1280.0)));
                set(&video_c, "height", &obj1("ideal", JsValue::from_f64(720.0)));
                let constraints = MediaStreamConstraints::new();
                constraints.set_video(&video_c);
                constraints.set_audio(&JsValue::FALSE);
                let result = async {
                    let md = web_sys::window().ok_or("no window")?.navigator().media_devices().map_err(|_| "no camera API")?;
                    let p = md.get_user_media_with_constraints(&constraints).map_err(|_| "getUserMedia failed")?;
                    JsFuture::from(p).await.map_err(|e| {
                        let name = Reflect::get(&e, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
                        match name.as_str() {
                            "NotAllowedError" => "Camera permission was denied",
                            "NotFoundError" => "No camera found",
                            "NotReadableError" => "The camera is in use by another app",
                            _ => "Could not start the camera",
                        }
                    })
                }
                .await;
                match result {
                    Ok(s) => {
                        let s: MediaStream = s.unchecked_into();
                        v.set_src_object(Some(&s));
                        let _ = v.play();
                        *st.borrow_mut() = Some(s);
                        *stat.borrow_mut() = "Camera on".into();
                        refresh_devices(ctx.clone());
                    }
                    Err(e) => *stat.borrow_mut() = e.to_string(),
                }
                ctx.request_repaint();
            });
        }
        Self {
            video,
            canvas,
            ctx2d,
            stream,
            status,
            last: -1.0,
        }
    }
}

impl CameraSource for WebCamera {
    fn poll(&mut self, now: f64) -> Option<Frame> {
        if self.video.ready_state() < 2 || now - self.last < 1.0 / 15.0 {
            return None;
        }
        let (w, h) = (self.video.video_width(), self.video.video_height());
        if w == 0 || h == 0 {
            return None;
        }
        let ctx = self.ctx2d.as_ref()?;
        if self.canvas.width() != w || self.canvas.height() != h {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
        }
        ctx.draw_image_with_html_video_element(&self.video, 0.0, 0.0).ok()?;
        let data = ctx.get_image_data(0.0, 0.0, w as f64, h as f64).ok()?;
        self.last = now;
        let mut status = self.status.borrow_mut();
        if !status.contains('×') {
            *status = format!("Camera on ({w}×{h})");
        }
        Some(Frame {
            width: w as usize,
            height: h as usize,
            rgba: data.data().0,
            time: now,
        })
    }

    fn status(&self) -> String {
        self.status.borrow().clone()
    }
}

impl Drop for WebCamera {
    fn drop(&mut self) {
        if let Some(s) = self.stream.borrow_mut().take() {
            for t in s.get_tracks().iter() {
                let t: web_sys::MediaStreamTrack = t.unchecked_into();
                t.stop();
            }
        }
        self.video.set_src_object(None);
    }
}
