//! Opening and saving files: native dialogs on desktop, file pickers and downloads in the
//! browser. Results arrive asynchronously in an inbox the app drains every frame.

use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Decide from the file name and contents.
    Auto,
    Tree,
    Animation,
    Pattern,
}

pub struct LoadedFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct Files {
    inbox: Arc<Mutex<Vec<(Purpose, LoadedFile)>>>,
    messages: Arc<Mutex<Vec<String>>>,
}

fn filter(purpose: Purpose) -> (&'static str, &'static [&'static str]) {
    match purpose {
        Purpose::Tree => ("Tree (YAML or GIFT CSV)", &["yaml", "yml", "json", "csv", "txt", "gift"]),
        Purpose::Animation => ("GIFT animation CSV", &["csv"]),
        Purpose::Pattern => ("Pattern script", &["rhai", "txt"]),
        Purpose::Auto => ("Supported files", &["yaml", "yml", "json", "csv", "txt", "gift", "rhai"]),
    }
}

impl Files {
    pub fn open(&self, purpose: Purpose, ctx: &egui::Context) {
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let (desc, exts) = filter(purpose);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let messages = self.messages.clone();
            std::thread::spawn(move || {
                if let Some(path) = rfd::FileDialog::new().add_filter(desc, exts).pick_file() {
                    match std::fs::read(&path) {
                        Ok(bytes) => {
                            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            inbox.lock().unwrap().push((purpose, LoadedFile { name, bytes }));
                        }
                        Err(e) => messages.lock().unwrap().push(format!("Could not read {}: {e}", path.display())),
                    }
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(handle) = rfd::AsyncFileDialog::new().add_filter(desc, exts).pick_file().await {
                let bytes = handle.read().await;
                inbox.lock().unwrap().push((purpose, LoadedFile { name: handle.file_name(), bytes }));
                ctx.request_repaint();
            }
        });
    }

    /// Accept a file dropped on the window.
    pub fn push(&self, purpose: Purpose, file: LoadedFile) {
        self.inbox.lock().unwrap().push((purpose, file));
    }

    pub fn drain(&self) -> Vec<(Purpose, LoadedFile)> {
        std::mem::take(&mut *self.inbox.lock().unwrap())
    }

    pub fn drain_messages(&self) -> Vec<String> {
        std::mem::take(&mut *self.messages.lock().unwrap())
    }

    /// Save bytes: a "save as" dialog on desktop, a download in the browser.
    pub fn save(&self, name: String, bytes: Vec<u8>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let messages = self.messages.clone();
            std::thread::spawn(move || {
                if let Some(path) = rfd::FileDialog::new().set_file_name(&name).save_file() {
                    let msg = match std::fs::write(&path, bytes) {
                        Ok(()) => format!("Saved {}", path.display()),
                        Err(e) => format!("Could not save {}: {e}", path.display()),
                    };
                    messages.lock().unwrap().push(msg);
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Err(e) = download(&name, &bytes) {
                self.messages.lock().unwrap().push(format!("Download failed: {e}"));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn download(name: &str, bytes: &[u8]) -> Result<(), String> {
    use wasm_bindgen::JsCast;
    let err = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&array);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/octet-stream");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts).map_err(err)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(err)?;
    let doc = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
    let a: web_sys::HtmlAnchorElement = doc.create_element("a").map_err(err)?.unchecked_into();
    a.set_href(&url);
    a.set_download(name);
    a.click();
    let _ = web_sys::Url::revoke_object_url(&url);
    Ok(())
}

/// What a file most likely is, from its name and first line.
pub fn classify(name: &str, bytes: &[u8]) -> Purpose {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".rhai") {
        return Purpose::Pattern;
    }
    if lower.ends_with(".yaml") || lower.ends_with(".yml") || lower.ends_with(".json") {
        return Purpose::Tree;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let first = head.trim_start_matches('\u{feff}').lines().next().unwrap_or("");
    if first.to_ascii_uppercase().starts_with("FRAME") || first.split(',').count() > 4 {
        Purpose::Animation
    } else if lower.ends_with(".csv") || lower.ends_with(".txt") || lower.ends_with(".gift") {
        Purpose::Tree
    } else if head.contains("fn pixel") || head.contains("fn frame") {
        Purpose::Pattern
    } else {
        Purpose::Tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies() {
        assert_eq!(classify("a.csv", b"FRAME_ID,R_0,G_0,B_0\n0,1,2,3"), Purpose::Animation);
        assert_eq!(classify("coords.csv", b"0.1,0.2,0.3\n"), Purpose::Tree);
        assert_eq!(classify("x.rhai", b""), Purpose::Pattern);
        assert_eq!(classify("tree.yaml", b"name: x"), Purpose::Tree);
        assert_eq!(classify("anim.csv", "\u{feff}FRAME,R_0".as_bytes()), Purpose::Animation);
    }
}
