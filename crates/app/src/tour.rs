//! Development aid: with `XMASTREE_TOUR=<dir>` the app walks through its main screens on
//! its own, saves a screenshot of each to `<dir>` and quits. Used to check the real UI.
//! With `XMASTREE_TOUR_SCAN=1` it instead scans a small simulated tree from four sides
//! through the real UI code paths, solves it and reports the accuracy.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::ViewportCommand;
use xmastree_core::Controller;
use xmastree_core::calib::ScanData;
use xmastree_core::calib::ScanView;

use crate::app::{Tab, XmasApp};
use crate::camera::CameraChoice;

pub struct Tour {
    dir: PathBuf,
    step: usize,
    next_at: f64,
    waiting_for_shot: Option<Arc<AtomicBool>>,
    scan_mode: bool,
    phone_mode: bool,
    truth: Vec<[f32; 3]>,
}

impl Tour {
    pub fn from_env() -> Option<Self> {
        let dir = std::env::var_os("XMASTREE_TOUR")?;
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let scan_mode = std::env::var_os("XMASTREE_TOUR_SCAN").is_some();
        let phone_mode = std::env::var_os("XMASTREE_TOUR_PHONE").is_some();
        Some(Self { dir, step: 0, next_at: 1.0, waiting_for_shot: None, scan_mode, phone_mode, truth: Vec::new() })
    }
}

impl XmasApp {
    pub fn tour_tick(&mut self, ctx: &egui::Context) {
        let Some(mut tour) = self.tour.take() else { return };
        if let Some(done) = &tour.waiting_for_shot {
            if done.load(Ordering::SeqCst) {
                tour.waiting_for_shot = None;
                tour.next_at = self.now + 0.3;
            }
        }
        if tour.waiting_for_shot.is_none() && self.now >= tour.next_at {
            let shot = |t: &mut Tour, name: &str, ctx: &egui::Context| {
                let done = Arc::new(AtomicBool::new(false));
                t.waiting_for_shot = Some(done.clone());
                let path = t.dir.join(format!("{name}.png"));
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let rgb: Vec<u8> = img.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
                    if let Ok(png) = xmastree_core::render::encode_png(&rgb, img.size[0] as u32, img.size[1] as u32) {
                        let _ = std::fs::write(&path, png);
                    }
                    done.store(true, Ordering::SeqCst);
                })));
            };
            if tour.phone_mode {
                let tabs = [Tab::Tree, Tab::Scan, Tab::Patterns, Tab::Ai];
                match tour.step {
                    0 => {
                        let h = std::env::var("XMASTREE_TOUR_HEIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(860.0);
                        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(400.0, h)));
                        self.s.welcome_done = true;
                        self.project.controllers = vec![
                            Controller::new("Main strip", "192.168.1.50", 300),
                            Controller::simulated(200),
                        ];
                        tour.next_at = self.now + 1.5;
                    }
                    k if k <= 8 && k % 2 == 1 => {
                        self.s.tab = tabs[(k - 1) / 2];
                        tour.next_at = self.now + 1.0;
                        self.export.open = self.s.tab == Tab::Patterns;
                        if self.s.tab == Tab::Scan {
                            // Show the scan controls in action.
                            self.s.camera = CameraChoice::Simulated;
                            let n = self.project.controller_led_count();
                            let scan = self.project.scan.get_or_insert_with(ScanData::default);
                            scan.views.push(ScanView::new(0.0, 4.0 / 3.0, n));
                            let idx = scan.views.len() - 1;
                            self.open_camera();
                            self.start_scan(idx, false, None);
                            tour.next_at = self.now + 6.0;
                        }
                    }
                    k if k <= 8 => shot(&mut tour, &format!("phone-{}", k / 2), ctx),
                    _ => ctx.send_viewport_cmd(ViewportCommand::Close),
                }
                tour.step += 1;
                ctx.request_repaint();
                self.tour = Some(tour);
                return;
            }
            if tour.scan_mode {
                self.scan_tour_step(&mut tour, ctx, shot);
                ctx.request_repaint();
                self.tour = Some(tour);
                return;
            }
            match tour.step {
                0 => {
                    if let Some(p) = self.library.iter().find(|p| p.name == "Fireworks").cloned() {
                        self.open_pattern(&p);
                    }
                    self.s.tab = Tab::Patterns;
                    tour.next_at = self.now + 3.0;
                }
                1 => shot(&mut tour, "1-patterns", ctx),
                2 => {
                    self.s.tab = Tab::Tree;
                    tour.next_at = self.now + 1.0;
                }
                3 => shot(&mut tour, "2-tree", ctx),
                4 => {
                    if !self.project.controllers.iter().any(|c| c.simulated) {
                        self.project.controllers.push(Controller::simulated(300));
                    }
                    self.s.tab = Tab::Scan;
                    self.s.camera = CameraChoice::Simulated;
                    tour.next_at = self.now + 0.5;
                }
                5 => {
                    let n = self.project.controller_led_count();
                    let scan = self.project.scan.get_or_insert_with(ScanData::default);
                    scan.views.push(ScanView::new(0.0, 4.0 / 3.0, n));
                    let idx = scan.views.len() - 1;
                    self.open_camera();
                    self.start_scan(idx, false, None);
                    tour.next_at = self.now + 6.0;
                }
                6 => shot(&mut tour, "3-scan", ctx),
                7 => {
                    self.s.tab = Tab::Ai;
                    tour.next_at = self.now + 1.0;
                }
                8 => shot(&mut tour, "4-ai", ctx),
                9 => {
                    self.close_camera();
                    self.s.tab = Tab::Patterns;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(430.0, 900.0)));
                    tour.next_at = self.now + 2.0;
                }
                10 => shot(&mut tour, "5-phone", ctx),
                _ => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
            tour.step += 1;
        }
        ctx.request_repaint();
        self.tour = Some(tour);
    }

    fn scan_tour_step(&mut self, tour: &mut Tour, ctx: &egui::Context, shot: impl Fn(&mut Tour, &str, &egui::Context)) {
        const N: usize = 60;
        let angles = [0.0f32, 90.0, 180.0, 270.0];
        match tour.step {
            0 => {
                self.project.controllers = vec![Controller::simulated(N)];
                self.project.leds.clear();
                self.project.scan = None;
                self.s.camera = CameraChoice::Simulated;
                self.s.scan.settle_ms = 200;
                self.s.tab = Tab::Scan;
                tour.next_at = self.now + 0.5;
                tour.step += 1;
            }
            k @ 1..=4 => {
                // Start view k when idle; wait while scanning.
                let idle = self.scan.scanner.as_ref().is_none_or(|s| !self.is_scanning() && s.phase() != xmastree_core::calib::scan::Phase::Paused);
                let started = self.project.scan.as_ref().map_or(0, |s| s.views.len());
                if started < k {
                    if idle {
                        tour.truth = self.sim_tree.positions.clone();
                        let scan = self.project.scan.get_or_insert_with(ScanData::default);
                        scan.views.push(ScanView::new(angles[k - 1], 4.0 / 3.0, N));
                        let idx = scan.views.len() - 1;
                        self.start_scan(idx, false, None);
                    }
                } else if idle {
                    let found = self.project.scan.as_ref().map_or(0, |s| s.views[k - 1].detected());
                    eprintln!("view {} ({}°) done: {found}/{N} found", k, angles[k - 1]);
                    tour.step += 1;
                } else if let Some(sc) = &mut self.scan.scanner {
                    if sc.phase() == xmastree_core::calib::scan::Phase::Review {
                        sc.accept();
                    }
                    if (self.now * 2.0) as u64 % 10 == 0 {
                        eprintln!(
                            "  scanning: {:?} {:?} status='{}' cam={:?} pending={:?}",
                            sc.phase(),
                            sc.progress(),
                            sc.status,
                            self.scan.camera.as_ref().map(|c| c.status()),
                            self.scan.pending_gen
                        );
                    }
                }
                tour.next_at = self.now + 0.2;
            }
            5 => {
                self.scan.result = None;
                let n = self.project.controller_led_count();
                // Same path as the "Compute 3D positions" button.
                self.run_solve_public(n);
                match &self.scan.result {
                    Some(r) => {
                        let mut errs: Vec<f32> = r
                            .positions
                            .iter()
                            .zip(&tour.truth)
                            .map(|(a, b)| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
                            .collect();
                        errs.sort_by(|a, b| a.total_cmp(b));
                        eprintln!(
                            "solve: median error {:.4}, max {:.4}, uncertain {}, camera ratio {:?}",
                            errs[errs.len() / 2],
                            errs[errs.len() - 1],
                            r.uncertain().len(),
                            r.camera_ratio
                        );
                    }
                    None => eprintln!("solve failed: {:?}", self.scan.solve_error),
                }
                self.close_camera();
                tour.next_at = self.now + 1.5;
                tour.step += 1;
            }
            6 => {
                shot(tour, "6-solved", ctx);
                tour.step += 1;
            }
            _ => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }
}
