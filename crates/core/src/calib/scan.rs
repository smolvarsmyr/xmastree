//! The scanning state machine for one camera view.
//!
//! The scanner is driven by the app: it hands out light commands ([`Scanner::poll_command`]),
//! is told when the lights have actually changed ([`Scanner::command_applied`]) and receives
//! every camera frame ([`Scanner::on_frame`]). Frames that arrive before the settle time has
//! passed are ignored, which absorbs network and camera latency.
//!
//! Cameras show the world with a delay (a webcam ~0.1 s, a phone streaming over Wi-Fi often
//! much more). At the start of a view the scanner therefore measures that delay by dimly
//! lighting every LED and timing how long the camera takes to see it, and sets the settle
//! time from it. As a second safety net, when the first frame for an LED shows nothing or
//! shows a blob exactly where the previous LED was, one more frame is examined.
//!
//! ```text
//!  start ─► Dark ─► Latency ─► Dark ─► Lit(led) ─┬─ confident & auto ─► next LED
//!                                                └─ otherwise ─► Review ─ accept / click / skip / retry / back
//! ```

use serde::{Deserialize, Serialize};

use super::detect::{DetectOptions, Detection, detect};
use super::image::GrayImage;
use super::{ScanPoint, ScanView};
use crate::color::Rgb;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanSettings {
    /// Time to wait after the lights changed before a frame is used.
    pub settle_ms: u32,
    /// Colour of the LED being located.
    pub color: Rgb,
    /// Advance automatically when the detection is confident.
    pub auto_advance: bool,
    /// Auto-accept detections at or above this confidence.
    pub min_confidence: f32,
    /// In auto mode, stop for review when an LED is not found (otherwise it is skipped).
    pub pause_on_miss: bool,
    /// Re-capture the dark reference every N LEDs (0 = only at the start).
    pub dark_refresh: usize,
    /// Processing resolution (frames are downsampled to at most this width).
    pub max_width: usize,
    /// Minimum brightness increase (0–255) for a detection.
    pub min_peak: f32,
    /// Measure the camera delay at the start of each view and adapt `settle_ms`.
    pub measure_latency: bool,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self {
            settle_ms: 350,
            color: Rgb::WHITE,
            auto_advance: true,
            min_confidence: 0.6,
            pause_on_miss: false,
            dark_refresh: 25,
            max_width: 640,
            min_peak: 25.0,
            measure_latency: true,
        }
    }
}

/// What the lights should show next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightCommand {
    AllOff,
    /// Every LED in one colour (used to measure the camera delay).
    All(Rgb),
    Single { index: usize, color: Rgb },
}

impl LightCommand {
    pub fn frame(&self, led_count: usize) -> Vec<Rgb> {
        match *self {
            LightCommand::AllOff => vec![Rgb::BLACK; led_count],
            LightCommand::All(c) => vec![c; led_count],
            LightCommand::Single { index, color } => {
                let mut v = vec![Rgb::BLACK; led_count];
                if index < led_count {
                    v[index] = color;
                }
                v
            }
        }
    }
}

/// Colour used while measuring the camera delay: dim, to keep the power draw low.
const LATENCY_COLOR: Rgb = Rgb::new(70, 70, 70);
/// Give up measuring the delay after this long.
const LATENCY_TIMEOUT: f64 = 5.0;

/// Fraction of pixels that got noticeably brighter than the dark frame.
fn changed_fraction(dark: &GrayImage, frame: &GrayImage) -> f32 {
    if !dark.same_size(frame) || frame.data.is_empty() {
        return 0.0;
    }
    let n = frame.data.iter().zip(&dark.data).filter(|(a, b)| *a - *b > 20.0).count();
    n as f32 / frame.data.len() as f32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LatencyStage {
    Off,
    WaitOn,
    WaitOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// Waiting for a frame with every LED off.
    Dark,
    /// Measuring how long the camera takes to show a change.
    Latency,
    /// Waiting for a frame with the current LED lit.
    Lit,
    /// Waiting for the user to accept, correct or skip the current LED.
    Review,
    Paused,
    Done,
}

pub struct Scanner {
    pub settings: ScanSettings,
    pub view: ScanView,
    order: Vec<usize>,
    cursor: usize,
    phase: Phase,
    paused_from: Phase,
    pending: Option<LightCommand>,
    in_flight: bool,
    applied_at: Option<f64>,
    dark: Option<GrayImage>,
    since_dark: usize,
    force_review: bool,
    latency_stage: LatencyStage,
    latency_on: f64,
    /// Camera delay measured for this view, in seconds.
    pub measured_latency: Option<f64>,
    /// The first frame for this LED looked stale; one more frame is being examined.
    rechecked: bool,
    /// Where the previously scanned LED was found (to spot frames that still show it).
    prev_point: Option<ScanPoint>,
    /// Latest detection for the current LED (shown to the user during review).
    pub detection: Option<Detection>,
    /// Difference image of the last lit frame (for display), with its detection.
    pub last_diff: Option<GrayImage>,
    pub status: String,
}

impl Scanner {
    pub fn new(view: ScanView, settings: ScanSettings) -> Self {
        Self {
            settings,
            view,
            order: Vec::new(),
            cursor: 0,
            phase: Phase::Idle,
            paused_from: Phase::Idle,
            pending: None,
            in_flight: false,
            applied_at: None,
            dark: None,
            since_dark: 0,
            force_review: false,
            latency_stage: LatencyStage::Off,
            latency_on: 0.0,
            measured_latency: None,
            rechecked: false,
            prev_point: None,
            detection: None,
            last_diff: None,
            status: "Ready".into(),
        }
    }

    /// Start (or restart) scanning the given LEDs in order.
    pub fn start(&mut self, order: Vec<usize>) {
        self.order = order;
        self.cursor = 0;
        self.detection = None;
        if self.order.is_empty() {
            self.phase = Phase::Done;
            self.status = "Nothing to scan".into();
            self.request(LightCommand::AllOff);
            return;
        }
        self.go_dark();
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Dark | Phase::Latency | Phase::Lit | Phase::Review)
    }

    /// LED currently being located.
    pub fn current_led(&self) -> Option<usize> {
        match self.phase {
            Phase::Idle | Phase::Done => None,
            _ => self.order.get(self.cursor).copied(),
        }
    }

    /// `(done, total)`.
    pub fn progress(&self) -> (usize, usize) {
        (self.cursor.min(self.order.len()), self.order.len())
    }

    /// The light command the app should send now, if any. Call
    /// [`Self::command_applied`] once the lights have changed.
    pub fn poll_command(&mut self) -> Option<LightCommand> {
        let c = self.pending.take();
        if c.is_some() {
            self.in_flight = true;
        }
        c
    }

    /// The lights now show the last polled command (`now` in seconds, same clock as frames).
    pub fn command_applied(&mut self, now: f64) {
        if self.in_flight && self.pending.is_none() {
            self.in_flight = false;
            self.applied_at = Some(now);
        }
    }

    fn request(&mut self, cmd: LightCommand) {
        self.pending = Some(cmd);
        self.in_flight = false;
        self.applied_at = None;
    }

    fn go_dark(&mut self) {
        self.phase = Phase::Dark;
        self.status = "Capturing reference frame with all lights off…".into();
        self.request(LightCommand::AllOff);
    }

    fn light_current(&mut self) {
        match self.order.get(self.cursor).copied() {
            Some(index) => {
                self.phase = Phase::Lit;
                self.detection = None;
                self.rechecked = false;
                self.status = format!("Looking for LED {index}…");
                self.request(LightCommand::Single {
                    index,
                    color: self.settings.color,
                });
            }
            None => self.finish(),
        }
    }

    fn finish(&mut self) {
        self.phase = Phase::Done;
        self.status = format!(
            "View done: found {} of {} LEDs",
            self.order.iter().filter(|&&i| self.view.points.get(i).is_some_and(|p| p.is_some())).count(),
            self.order.len()
        );
        self.request(LightCommand::AllOff);
    }

    fn ready(&self, frame_time: f64) -> bool {
        match self.applied_at {
            Some(t) => frame_time >= t + self.settings.settle_ms as f64 / 1000.0,
            None => false,
        }
    }

    fn begin_latency(&mut self) {
        self.phase = Phase::Latency;
        self.latency_stage = LatencyStage::WaitOn;
        self.status = "Measuring the camera delay…".into();
        self.request(LightCommand::All(LATENCY_COLOR));
    }

    /// Latency measurement: every frame counts, there is no settle time.
    fn latency_frame(&mut self, frame: &GrayImage, frame_time: f64) {
        let (Some(applied), Some(dark)) = (self.applied_at, &self.dark) else { return };
        let elapsed = frame_time - applied;
        let changed = changed_fraction(dark, frame);
        match self.latency_stage {
            LatencyStage::WaitOn => {
                if changed > 0.002 {
                    self.latency_on = elapsed;
                    self.latency_stage = LatencyStage::WaitOff;
                    self.request(LightCommand::AllOff);
                } else if elapsed > LATENCY_TIMEOUT {
                    self.latency_stage = LatencyStage::Off;
                    self.measured_latency = Some(f64::NAN);
                    self.paused_from = Phase::Dark;
                    self.phase = Phase::Paused;
                    self.status = "The camera did not see the lights come on. Check that the camera shows the tree \
                                   and that the controllers are reachable, then resume."
                        .into();
                    self.request(LightCommand::AllOff);
                }
            }
            LatencyStage::WaitOff => {
                if changed < 0.0005 || elapsed > LATENCY_TIMEOUT {
                    let delay = self.latency_on.max(elapsed.min(LATENCY_TIMEOUT));
                    self.measured_latency = Some(delay);
                    self.settings.settle_ms = ((delay * 1.3 + 0.1) * 1000.0).clamp(150.0, 3000.0) as u32;
                    self.latency_stage = LatencyStage::Off;
                    self.go_dark();
                    self.status = format!(
                        "Camera delay {:.0} ms, waiting {} ms per LED. Capturing reference frame…",
                        delay * 1000.0,
                        self.settings.settle_ms
                    );
                }
            }
            LatencyStage::Off => {}
        }
    }

    /// Feed a camera frame (already converted to grayscale).
    pub fn on_frame(&mut self, frame: &GrayImage, frame_time: f64) {
        if self.phase == Phase::Latency {
            self.latency_frame(frame, frame_time);
            return;
        }
        if !self.ready(frame_time) {
            return;
        }
        match self.phase {
            Phase::Dark => {
                self.dark = Some(frame.clone());
                self.since_dark = 0;
                if self.settings.measure_latency && self.measured_latency.is_none() {
                    self.begin_latency();
                } else {
                    self.light_current();
                }
            }
            Phase::Lit => {
                let Some(dark) = &self.dark else {
                    self.go_dark();
                    return;
                };
                if !dark.same_size(frame) {
                    // Camera resolution changed: take a new reference.
                    self.go_dark();
                    return;
                }
                let opts = DetectOptions {
                    min_peak: self.settings.min_peak,
                    ..Default::default()
                };
                let det = detect(dark, frame, &opts);
                self.last_diff = Some(frame.positive_diff(dark));
                self.detection = det;
                // A frame that shows nothing, or still shows the previous LED, may simply be
                // older than it claims: look at one more frame before deciding.
                let aspect = self.view.aspect.max(0.1);
                let stale = match (det, self.prev_point) {
                    (None, _) => true,
                    (Some(d), Some(p)) => ((d.u - p.u) * aspect).hypot(d.v - p.v) < 0.012,
                    (Some(_), None) => false,
                };
                if stale && !self.rechecked {
                    self.rechecked = true;
                    self.applied_at = Some(frame_time - self.settings.settle_ms as f64 / 2000.0);
                    return;
                }
                self.applied_at = None; // use exactly one frame per lighting
                let led = self.order[self.cursor];
                let review = self.force_review || !self.settings.auto_advance;
                match det {
                    Some(d) if !review && d.confidence >= self.settings.min_confidence => {
                        self.record(led, Some(point(&d, false)));
                        self.advance();
                    }
                    None if !review && !self.settings.pause_on_miss => {
                        self.record(led, None);
                        self.advance();
                    }
                    _ => {
                        self.phase = Phase::Review;
                        self.status = match det {
                            Some(d) => format!(
                                "LED {led}: found with confidence {:.0}% — accept, click the right spot, or skip",
                                d.confidence * 100.0
                            ),
                            None => format!("LED {led}: not found — click where it is, or skip if hidden"),
                        };
                    }
                }
            }
            _ => {}
        }
    }

    fn record(&mut self, led: usize, p: Option<ScanPoint>) {
        self.view.set(led, p);
        self.prev_point = p;
    }

    fn advance(&mut self) {
        self.force_review = false;
        self.cursor += 1;
        self.since_dark += 1;
        if self.cursor >= self.order.len() {
            self.finish();
        } else if self.settings.dark_refresh > 0 && self.since_dark >= self.settings.dark_refresh {
            self.go_dark();
        } else {
            self.light_current();
        }
    }

    /// Accept the automatic detection (or mark as hidden if there was none).
    pub fn accept(&mut self) {
        if self.phase != Phase::Review {
            return;
        }
        let led = self.order[self.cursor];
        let p = self.detection.map(|d| point(&d, false));
        self.record(led, p);
        self.advance();
    }

    /// The user clicked the LED's position (normalised image coordinates).
    pub fn accept_at(&mut self, u: f32, v: f32) {
        if !matches!(self.phase, Phase::Review | Phase::Lit) {
            return;
        }
        let led = self.order[self.cursor];
        self.record(
            led,
            Some(ScanPoint {
                u: u.clamp(0.0, 1.0),
                v: v.clamp(0.0, 1.0),
                confidence: 1.0,
                manual: true,
            }),
        );
        self.advance();
    }

    /// The LED is not visible from this side.
    pub fn skip(&mut self) {
        if !matches!(self.phase, Phase::Review | Phase::Lit) {
            return;
        }
        let led = self.order[self.cursor];
        self.record(led, None);
        self.advance();
    }

    /// Light the current LED again (with a fresh reference frame).
    pub fn retry(&mut self) {
        if matches!(self.phase, Phase::Review | Phase::Lit) {
            self.force_review = true;
            self.go_dark();
        }
    }

    /// Go back to the previous LED and review it.
    pub fn back(&mut self) {
        if !matches!(self.phase, Phase::Review | Phase::Lit | Phase::Done | Phase::Dark) {
            return;
        }
        if self.phase == Phase::Done {
            self.cursor = self.order.len();
        }
        self.cursor = self.cursor.saturating_sub(1);
        self.force_review = true;
        self.go_dark();
    }

    pub fn pause(&mut self) {
        if self.is_active() {
            if self.phase == Phase::Latency {
                self.latency_stage = LatencyStage::Off;
                self.measured_latency = None;
            }
            self.paused_from = self.phase;
            self.phase = Phase::Paused;
            self.status = "Paused".into();
            self.pending = None;
            self.in_flight = false;
            self.applied_at = None;
        }
    }

    pub fn resume(&mut self) {
        if self.phase == Phase::Paused {
            if self.measured_latency.is_some_and(f64::is_nan) {
                // The delay could not be measured; continue with the configured settle time.
                self.measured_latency = Some(self.settings.settle_ms as f64 / 1000.0);
            }
            match self.paused_from {
                Phase::Review => {
                    self.force_review = true;
                    self.go_dark();
                }
                _ => self.go_dark(),
            }
        }
    }

    pub fn stop(&mut self) {
        self.phase = Phase::Idle;
        self.status = "Stopped".into();
        self.request(LightCommand::AllOff);
    }
}

fn point(d: &Detection, manual: bool) -> ScanPoint {
    ScanPoint {
        u: d.u,
        v: d.v,
        confidence: d.confidence,
        manual,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drive a scanner against a fake world where LED i appears at a known pixel.
    fn run_world(settings: ScanSettings, n: usize, hidden: &[usize]) -> Scanner {
        let mut s = Scanner::new(ScanView::new(0.0, 4.0 / 3.0, n), settings);
        s.start((0..n).collect());
        let mut lit: Option<usize> = None;
        let mut t = 0.0;
        for _ in 0..(n * 20) {
            if let Some(cmd) = s.poll_command() {
                lit = match cmd {
                    LightCommand::AllOff | LightCommand::All(_) => None,
                    LightCommand::Single { index, .. } => Some(index),
                };
                s.command_applied(t);
            }
            let mut img = GrayImage::new(80, 60);
            if let Some(i) = lit.filter(|i| !hidden.contains(i)) {
                let (cx, cy) = (5 + (i * 7) % 70, 5 + (i * 3) % 50);
                for dy in 0..3 {
                    for dx in 0..3 {
                        img.data[(cy + dy) * 80 + cx + dx] = 200.0;
                    }
                }
            }
            s.on_frame(&img, t);
            t += 0.1;
            if s.phase() == Phase::Done {
                break;
            }
        }
        s
    }

    #[test]
    fn auto_scan_finds_all_and_skips_hidden() {
        let s = run_world(ScanSettings { dark_refresh: 4, measure_latency: false, ..Default::default() }, 10, &[3]);
        assert_eq!(s.phase(), Phase::Done);
        assert_eq!(s.view.detected(), 9);
        assert!(s.view.points[3].is_none());
        let p = s.view.points[2].unwrap();
        assert!((p.u * 80.0 - (5.0 + 14.0 + 1.5)).abs() < 0.6, "{p:?}");
    }

    #[test]
    fn measures_camera_delay() {
        // The camera shows the lights 0.4 s late.
        let mut s = Scanner::new(ScanView::new(0.0, 1.0, 4), ScanSettings::default());
        s.start(vec![0, 1, 2, 3]);
        let mut history: Vec<(f64, Vec<Rgb>)> = vec![(-1.0, vec![Rgb::BLACK; 4])];
        let mut t = 0.0;
        while s.measured_latency.is_none() && t < 10.0 {
            if let Some(cmd) = s.poll_command() {
                history.push((t, cmd.frame(4)));
                s.command_applied(t);
            }
            let shown = &history.iter().rev().find(|(ht, _)| *ht <= t - 0.4).unwrap().1;
            let mut img = GrayImage::new(40, 40);
            for (k, c) in shown.iter().enumerate() {
                if !c.is_black() {
                    for p in &mut img.data[k * 200..k * 200 + 60] {
                        *p = 200.0;
                    }
                }
            }
            s.on_frame(&img, t);
            t += 0.05;
        }
        let d = s.measured_latency.expect("measured");
        assert!((0.35..0.5).contains(&d), "delay {d}");
        assert!(s.settings.settle_ms >= 550, "settle {}", s.settings.settle_ms);
        assert_eq!(s.phase(), Phase::Dark);
    }

    #[test]
    fn manual_mode_waits_for_user() {
        let mut s = Scanner::new(
            ScanView::new(0.0, 1.0, 3),
            ScanSettings { auto_advance: false, measure_latency: false, ..Default::default() },
        );
        s.start(vec![0, 1, 2]);
        let mut t = 0.0;
        let mut lit = None;
        for _ in 0..20 {
            if let Some(cmd) = s.poll_command() {
                lit = matches!(cmd, LightCommand::Single { .. }).then_some(());
                s.command_applied(t);
            }
            let mut img = GrayImage::new(40, 40);
            if lit.is_some() {
                img.data[20 * 40 + 20] = 255.0;
                img.data[20 * 40 + 21] = 255.0;
            }
            s.on_frame(&img, t);
            t += 0.2;
        }
        assert_eq!(s.phase(), Phase::Review);
        assert_eq!(s.current_led(), Some(0));
        s.accept_at(0.25, 0.75);
        assert!(s.view.points[0].unwrap().manual);
        assert_eq!(s.current_led(), Some(1));
        s.skip();
        assert_eq!(s.current_led(), Some(2));
        s.back();
        assert_eq!(s.current_led(), Some(1));
    }
}
