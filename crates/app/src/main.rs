//! xmastree: scan, visualise and program 3D Christmas tree lights driven by WLED.
//!
//! Desktop: `xmastree` opens the app; `xmastree mcp`, `xmastree play …` etc. run the
//! command line tools (see `xmastree help`). Web: built with `trunk` (see `index.html`).

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod camera;
mod editor;
mod files;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_host;
#[cfg(not(target_arch = "wasm32"))]
mod tour;
mod output;
mod playback;
mod ui_ai;
mod ui_export;
mod ui_patterns;
mod ui_scan;
mod ui_tree;
mod viewer;
#[cfg(target_arch = "wasm32")]
mod web_output;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first() {
        if !first.starts_with("--") || first == "--help" {
            std::process::exit(xmastree_mcp::cli::run(&args));
        }
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("xmastree")
            .with_app_id("xmastree")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([360.0, 480.0]),
        // Keep the app's own settings next to the tree file when XMASTREE_HOME is set.
        persistence_path: std::env::var_os("XMASTREE_HOME").map(|h| std::path::PathBuf::from(h).join("app.ron")),
        ..Default::default()
    };
    eframe::run_native("xmastree", options, Box::new(|cc| Ok(Box::new(app::XmasApp::new(cc)))))
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast as _;
    eframe::WebLogger::init(log::LevelFilter::Warn).ok();
    let web_options = eframe::WebOptions::default();
    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window().expect("no window").document().expect("no document");
        let canvas = document
            .get_element_by_id("the_canvas_id")
            .expect("missing canvas")
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .expect("not a canvas");
        let result = eframe::WebRunner::new()
            .start(canvas, web_options, Box::new(|cc| Ok(Box::new(app::XmasApp::new(cc)))))
            .await;
        if let Some(loading) = document.get_element_by_id("loading_text") {
            match result {
                Ok(()) => loading.remove(),
                Err(e) => {
                    loading.set_inner_html("<p>The app crashed. See the developer console for details.</p>");
                    panic!("Failed to start eframe: {e:?}");
                }
            }
        }
    });
}
