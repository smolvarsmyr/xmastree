//! Local webcams on desktop via nokhwa (V4L2, Media Foundation, AVFoundation).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nokhwa::Camera;
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{ApiBackend, CameraIndex, RequestedFormat, RequestedFormatType, Resolution};

use super::{CameraSource, Frame};

pub fn list_devices() -> Vec<(String, String)> {
    let backend = nokhwa::native_api_backend().unwrap_or(ApiBackend::Auto);
    match nokhwa::query(backend) {
        Ok(list) => list
            .into_iter()
            .map(|c| {
                let id = match c.index() {
                    CameraIndex::Index(i) => i.to_string(),
                    CameraIndex::String(s) => s.clone(),
                };
                (id, c.human_name())
            })
            .collect(),
        Err(e) => {
            log::warn!("camera query failed: {e}");
            Vec::new()
        }
    }
}

struct Shared {
    latest: Mutex<Option<(usize, usize, Vec<u8>)>>,
    status: Mutex<String>,
    stop: AtomicBool,
}

pub struct NativeCamera {
    shared: Arc<Shared>,
}

impl NativeCamera {
    pub fn open(index: u32, ctx: egui::Context) -> Self {
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            status: Mutex::new("Opening camera…".into()),
            stop: AtomicBool::new(false),
        });
        let sh = shared.clone();
        std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || capture_loop(index, sh, ctx))
            .ok();
        Self { shared }
    }
}

fn capture_loop(index: u32, sh: Arc<Shared>, ctx: egui::Context) {
    #[cfg(target_os = "macos")]
    nokhwa::nokhwa_initialize(|_| {});
    let requested = RequestedFormat::new::<RgbFormat>(RequestedFormatType::HighestResolution(Resolution::new(1280, 720)));
    let mut cam = match Camera::new(CameraIndex::Index(index), requested).or_else(|_| {
        Camera::new(
            CameraIndex::Index(index),
            RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate),
        )
    }) {
        Ok(c) => c,
        Err(e) => {
            *sh.status.lock().unwrap() = format!("Could not open camera {index}: {e}");
            ctx.request_repaint();
            return;
        }
    };
    if let Err(e) = cam.open_stream() {
        *sh.status.lock().unwrap() = format!("Could not start camera {index}: {e}");
        ctx.request_repaint();
        return;
    }
    let res = cam.resolution();
    *sh.status.lock().unwrap() = format!("{} ({}×{})", cam.info().human_name(), res.width(), res.height());
    let mut errors = 0;
    while !sh.stop.load(Ordering::SeqCst) {
        match cam.frame() {
            Ok(buf) => {
                let r = buf.resolution();
                let (w, h) = (r.width() as usize, r.height() as usize);
                let mut rgb = vec![0u8; w * h * 3];
                if buf.decode_image_to_buffer::<RgbFormat>(&mut rgb).is_ok() {
                    let mut rgba = Vec::with_capacity(w * h * 4);
                    for p in rgb.chunks_exact(3) {
                        rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                    }
                    *sh.latest.lock().unwrap() = Some((w, h, rgba));
                    ctx.request_repaint();
                    errors = 0;
                }
            }
            Err(e) => {
                errors += 1;
                if errors > 30 {
                    *sh.status.lock().unwrap() = format!("Camera stopped: {e}");
                    ctx.request_repaint();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
        }
    }
    let _ = cam.stop_stream();
}

impl CameraSource for NativeCamera {
    fn poll(&mut self, now: f64) -> Option<Frame> {
        let (width, height, rgba) = self.shared.latest.lock().unwrap().take()?;
        Some(Frame { width, height, rgba, time: now })
    }

    fn status(&self) -> String {
        self.shared.status.lock().unwrap().clone()
    }
}

impl Drop for NativeCamera {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}
