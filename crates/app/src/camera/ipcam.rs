//! Network cameras on desktop: a URL that returns JPEG snapshots (e.g. `http://phone:8080/shot.jpg`
//! from an "IP Webcam" style app) or an MJPEG stream (`multipart/x-mixed-replace`).

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::{CameraSource, Frame};

struct Shared {
    latest: Mutex<Option<(usize, usize, Vec<u8>)>>,
    status: Mutex<String>,
    stop: AtomicBool,
}

pub struct NetworkCamera {
    shared: Arc<Shared>,
}

fn decode(jpeg: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut dec = JpegDecoder::new_with_options(std::io::Cursor::new(jpeg), opts);
    let px = dec.decode().map_err(|e| format!("bad JPEG: {e:?}"))?;
    let info = dec.info().ok_or("no image info")?;
    Ok((info.width as usize, info.height as usize, px))
}

impl NetworkCamera {
    pub fn open(url: String, ctx: egui::Context) -> Self {
        let shared = Arc::new(Shared {
            latest: Mutex::new(None),
            status: Mutex::new(format!("Connecting to {url}…")),
            stop: AtomicBool::new(false),
        });
        let sh = shared.clone();
        std::thread::Builder::new()
            .name("network-camera".into())
            .spawn(move || run(url, sh, ctx))
            .ok();
        Self { shared }
    }
}

fn set_status(sh: &Shared, s: String) {
    *sh.status.lock().unwrap() = s;
}

fn run(url: String, sh: Arc<Shared>, ctx: egui::Context) {
    let agent = xmastree_core::net::http_agent(Duration::from_secs(5));
    let stream_agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(5)))
        .http_status_as_error(true)
        .build()
        .into();
    while !sh.stop.load(Ordering::SeqCst) {
        let resp = stream_agent.get(&url).call();
        let mut resp = match resp {
            Ok(r) => r,
            Err(e) => {
                set_status(&sh, format!("Cannot reach {url}: {e}"));
                ctx.request_repaint();
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        let ctype = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ctype.starts_with("multipart") {
            set_status(&sh, format!("MJPEG stream {url}"));
            let mut reader = resp.body_mut().as_reader();
            let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
            let mut chunk = vec![0u8; 64 * 1024];
            while !sh.stop.load(Ordering::SeqCst) {
                let n = match reader.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                // Extract complete JPEGs (SOI ... EOI); keep only the newest.
                let mut newest: Option<Vec<u8>> = None;
                loop {
                    let Some(start) = buf.windows(2).position(|w| w == [0xFF, 0xD8]) else {
                        buf.clear();
                        break;
                    };
                    let Some(end) = buf[start + 2..].windows(2).position(|w| w == [0xFF, 0xD9]) else {
                        buf.drain(..start);
                        break;
                    };
                    let end = start + 2 + end + 2;
                    newest = Some(buf[start..end].to_vec());
                    buf.drain(..end);
                }
                if let Some(jpeg) = newest {
                    match decode(&jpeg) {
                        Ok(img) => {
                            *sh.latest.lock().unwrap() = Some(img);
                            ctx.request_repaint();
                        }
                        Err(e) => set_status(&sh, e),
                    }
                }
                if buf.len() > 8 << 20 {
                    buf.clear();
                }
            }
        } else {
            // Snapshot URL: fetch a still image repeatedly.
            let mut first = Some(resp);
            while !sh.stop.load(Ordering::SeqCst) {
                let r = match first.take() {
                    Some(r) => Ok(r),
                    None => agent.get(&url).call(),
                };
                match r {
                    Ok(mut r) => {
                        let mut bytes = Vec::new();
                        if r.body_mut().as_reader().take(32 << 20).read_to_end(&mut bytes).is_ok() {
                            match decode(&bytes) {
                                Ok(img) => {
                                    let (w, h) = (img.0, img.1);
                                    *sh.latest.lock().unwrap() = Some(img);
                                    set_status(&sh, format!("Snapshots from {url} ({w}×{h})"));
                                    ctx.request_repaint();
                                }
                                Err(e) => set_status(&sh, format!("{url} did not return a JPEG image ({e})")),
                            }
                        }
                    }
                    Err(e) => {
                        set_status(&sh, format!("Cannot reach {url}: {e}"));
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    }
}

impl CameraSource for NetworkCamera {
    fn poll(&mut self, now: f64) -> Option<Frame> {
        let (width, height, rgba) = self.shared.latest.lock().unwrap().take()?;
        Some(Frame { width, height, rgba, time: now })
    }

    fn status(&self) -> String {
        self.shared.status.lock().unwrap().clone()
    }
}

impl Drop for NetworkCamera {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}
