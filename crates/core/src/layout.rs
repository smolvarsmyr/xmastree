//! The tree project: light controllers plus the 3D position of every LED.
//!
//! Projects are stored as YAML (`*.tree.yaml`). The legacy GIFT coordinate CSV used by
//! Matt Parker's 2021 tree (`x,y,z` per line) can be imported and exported.
//!
//! Coordinates follow the GIFT convention: `z` points up and starts at 0 at the lowest
//! light, the trunk is the line `x = y = 0`, and `x`/`y` are scaled so the widest light
//! sits at ±1. `z` uses the same scale, so a typical tree is 2.5–3.5 units tall.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::calib::ScanData;

pub const FORMAT_TAG: &str = "xmastree/1";

/// How LED data is pushed to a WLED controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// DDP over UDP on desktop builds, HTTP JSON in the browser.
    #[default]
    Auto,
    /// Distributed Display Protocol over UDP port 4048 (desktop only, fastest).
    Ddp,
    /// WLED JSON API over HTTP (`/json/state`, segment `i` property). Works everywhere.
    Json,
    /// DDP packets over WLED's `/ws` WebSocket (needs recent WLED firmware).
    Ws,
}

impl Protocol {
    pub const ALL: [Protocol; 4] = [Protocol::Auto, Protocol::Ddp, Protocol::Json, Protocol::Ws];

    pub fn label(self) -> &'static str {
        match self {
            Protocol::Auto => "Auto",
            Protocol::Ddp => "DDP (UDP)",
            Protocol::Json => "JSON API (HTTP)",
            Protocol::Ws => "WebSocket DDP",
        }
    }
}

/// One WLED device driving a strip. LEDs are numbered globally in controller order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Controller {
    #[serde(default)]
    pub name: String,
    /// IP address or host name, optionally with `:port` for the HTTP API.
    pub host: String,
    pub led_count: usize,
    #[serde(default)]
    pub protocol: Protocol,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Use the built-in simulator instead of real hardware (for demos and tests).
    #[serde(default, skip_serializing_if = "is_false")]
    pub simulated: bool,
}

fn default_true() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Controller {
    pub fn new(name: impl Into<String>, host: impl Into<String>, led_count: usize) -> Self {
        Self {
            name: name.into(),
            host: host.into(),
            led_count,
            protocol: Protocol::Auto,
            enabled: true,
            simulated: false,
        }
    }

    pub fn simulated(led_count: usize) -> Self {
        Self {
            name: "Simulated tree".into(),
            host: "simulator".into(),
            led_count,
            protocol: Protocol::Auto,
            enabled: true,
            simulated: true,
        }
    }

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.host
        } else {
            &self.name
        }
    }
}

/// A tree: its controllers, LED positions and (optionally) the raw camera scan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub controllers: Vec<Controller>,
    /// GIFT coordinates per LED, in global LED order.
    #[serde(default)]
    pub leds: Vec<[f32; 3]>,
    /// LEDs whose position was estimated (interpolated or corrected) rather than measured.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<usize>,
    /// Raw 2D detections from the camera scan, kept so the 3D solve can be redone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<ScanData>,
}

fn default_format() -> String {
    FORMAT_TAG.to_string()
}

impl Default for Project {
    fn default() -> Self {
        Self {
            format: default_format(),
            name: "My tree".into(),
            controllers: Vec::new(),
            leds: Vec::new(),
            uncertain: Vec::new(),
            scan: None,
        }
    }
}

impl Project {
    /// Matt Parker's 2021 tree (500 LEDs), bundled as a demo layout.
    pub fn matt_parker_2021() -> Self {
        let leds = parse_coords_csv(include_str!("../assets/coords_2021.csv"))
            .expect("bundled coordinates parse");
        Self {
            name: "Matt Parker's 2021 tree".into(),
            leds,
            ..Default::default()
        }
    }

    /// Number of LEDs addressed by the (enabled) controllers.
    pub fn controller_led_count(&self) -> usize {
        self.controllers.iter().filter(|c| c.enabled).map(|c| c.led_count).sum()
    }

    /// Number of LEDs the project knows about: positions if any, else the controller total.
    pub fn led_count(&self) -> usize {
        if self.leds.is_empty() {
            self.controller_led_count()
        } else {
            self.leds.len()
        }
    }

    /// Global LED range of every enabled controller, in order.
    pub fn controller_ranges(&self) -> Vec<(usize, Range<usize>)> {
        let mut start = 0;
        let mut out = Vec::new();
        for (i, c) in self.controllers.iter().enumerate() {
            if !c.enabled {
                continue;
            }
            out.push((i, start..start + c.led_count));
            start += c.led_count;
        }
        out
    }

    /// Global indices at which a new strip starts (LED `i` is not physically next to `i - 1`).
    pub fn chain_breaks(&self) -> Vec<usize> {
        self.controller_ranges()
            .iter()
            .map(|(_, r)| r.start)
            .filter(|&s| s > 0)
            .collect()
    }

    /// Positions to use for display and rendering. When the tree has not been scanned yet a
    /// conical spiral placeholder is generated so patterns can still be previewed.
    pub fn positions(&self) -> Vec<[f32; 3]> {
        if !self.leds.is_empty() {
            return self.leds.clone();
        }
        placeholder_positions(self.controller_led_count().max(1))
    }

    pub fn has_positions(&self) -> bool {
        !self.leds.is_empty()
    }

    pub fn from_yaml(text: &str) -> Result<Self, String> {
        let mut p: Project = serde_yaml_ng::from_str(text).map_err(|e| format!("Invalid tree file: {e}"))?;
        let limit = p.leds.len().max(p.controller_led_count());
        p.uncertain.retain(|&i| i < limit);
        p.uncertain.sort_unstable();
        p.uncertain.dedup();
        Ok(p)
    }

    /// Serialise as YAML. Coordinates are written one LED per line in flow style.
    pub fn to_yaml(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        s.push_str("# xmastree tree file. LED coordinates use the GIFT convention:\n");
        s.push_str("# z is up from 0 at the lowest light, the trunk is x = y = 0, and x/y are scaled to -1..1.\n");
        let _ = writeln!(s, "format: {}", FORMAT_TAG);
        let _ = writeln!(s, "name: {}", yaml_str(&self.name));
        if self.controllers.is_empty() {
            s.push_str("controllers: []\n");
        } else {
            s.push_str("controllers:\n");
            for c in &self.controllers {
                let _ = writeln!(s, "  - name: {}", yaml_str(&c.name));
                let _ = writeln!(s, "    host: {}", yaml_str(&c.host));
                let _ = writeln!(s, "    led_count: {}", c.led_count);
                let _ = writeln!(s, "    protocol: {}", protocol_tag(c.protocol));
                let _ = writeln!(s, "    enabled: {}", c.enabled);
                if c.simulated {
                    s.push_str("    simulated: true\n");
                }
            }
        }
        if self.leds.is_empty() {
            s.push_str("leds: []\n");
        } else {
            let _ = writeln!(s, "leds: # {} LEDs, [x, y, z]", self.leds.len());
            for (i, p) in self.leds.iter().enumerate() {
                let _ = writeln!(s, "  - [{}, {}, {}] # {}", fmt_num(p[0]), fmt_num(p[1]), fmt_num(p[2]), i);
            }
        }
        if !self.uncertain.is_empty() {
            let list: Vec<String> = self.uncertain.iter().map(|i| i.to_string()).collect();
            let _ = writeln!(s, "uncertain: [{}]", list.join(", "));
        }
        if let Some(scan) = &self.scan {
            s.push_str("scan:\n");
            if scan.views.is_empty() {
                s.push_str("  views: []\n");
            } else {
                s.push_str("  views:\n");
                for v in &scan.views {
                    let _ = writeln!(s, "    - angle: {}", fmt_num(v.angle));
                    let _ = writeln!(s, "      aspect: {}", fmt_num(v.aspect));
                    if !v.label.is_empty() {
                        let _ = writeln!(s, "      label: {}", yaml_str(&v.label));
                    }
                    if v.points.is_empty() {
                        s.push_str("      points: []\n");
                    } else {
                        s.push_str("      points:\n");
                        for p in &v.points {
                            match p {
                                None => s.push_str("        - null\n"),
                                Some(p) if p.manual => {
                                    let _ = writeln!(
                                        s,
                                        "        - [{}, {}, {}, true]",
                                        fmt_num(p.u),
                                        fmt_num(p.v),
                                        fmt_num(p.confidence)
                                    );
                                }
                                Some(p) => {
                                    let _ = writeln!(
                                        s,
                                        "        - [{}, {}, {}]",
                                        fmt_num(p.u),
                                        fmt_num(p.v),
                                        fmt_num(p.confidence)
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        s
    }

    /// Load a project from any supported text format, guessing from the content.
    /// Accepts the YAML/JSON project format and GIFT coordinate CSV files.
    pub fn from_any(text: &str, file_name: &str) -> Result<Self, String> {
        let lower = file_name.to_ascii_lowercase();
        let t = text.trim_start_matches('\u{feff}').trim_start();
        let looks_csv = lower.ends_with(".csv") || lower.ends_with(".txt") || lower.ends_with(".gift");
        if looks_csv || t.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '[' || c == '.') {
            let leds = parse_coords_csv(text)?;
            let name = file_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(file_name)
                .trim_end_matches(".csv")
                .to_string();
            return Ok(Project {
                name,
                leds,
                ..Default::default()
            });
        }
        Project::from_yaml(text)
    }

    pub fn coords_csv(&self) -> String {
        write_coords_csv(&self.leds)
    }

    pub fn bounds(&self) -> Bounds {
        Bounds::of(&self.positions())
    }
}

fn protocol_tag(p: Protocol) -> &'static str {
    match p {
        Protocol::Auto => "auto",
        Protocol::Ddp => "ddp",
        Protocol::Json => "json",
        Protocol::Ws => "ws",
    }
}

/// A YAML-safe scalar (JSON string syntax is valid YAML).
fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Compact number formatting: at most 5 decimals, no trailing zeros.
pub(crate) fn fmt_num(v: f32) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let mut s = format!("{:.5}", v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// Axis-aligned bounding box of a set of positions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Bounds {
    pub fn of(points: &[[f32; 3]]) -> Bounds {
        if points.is_empty() {
            return Bounds {
                min: [-1.0, -1.0, 0.0],
                max: [1.0, 1.0, 3.0],
            };
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in points {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        Bounds { min, max }
    }

    pub fn center(&self) -> [f32; 3] {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
            (self.min[2] + self.max[2]) * 0.5,
        ]
    }

    pub fn height(&self) -> f32 {
        self.max[2] - self.min[2]
    }

    /// Largest horizontal distance of any point from the trunk axis (x = y = 0).
    pub fn radius_of(points: &[[f32; 3]]) -> f32 {
        points.iter().map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt()).fold(0.0, f32::max)
    }
}

/// Parse a GIFT coordinate file: one `x,y,z` triple per line.
///
/// Tolerates a UTF-8 BOM, a header line, `[x, y, z]` brackets, whitespace or `;` separators,
/// and a leading index column (`i,x,y,z`).
pub fn parse_coords_csv(text: &str) -> Result<Vec<[f32; 3]>, String> {
    let mut out = Vec::new();
    for (line_no, raw) in text.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cleaned: String = line
            .chars()
            .map(|c| if matches!(c, '[' | ']' | '(' | ')' | ';' | '\t') { ' ' } else { c })
            .collect();
        let parts: Vec<&str> = cleaned
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        let nums: Result<Vec<f32>, _> = parts.iter().map(|p| p.parse::<f32>()).collect();
        match nums {
            Ok(n) if n.len() == 3 => out.push([n[0], n[1], n[2]]),
            Ok(n) if n.len() == 4 => out.push([n[1], n[2], n[3]]),
            Ok(n) => {
                return Err(format!(
                    "Line {}: expected 3 numbers (x,y,z) but found {}",
                    line_no + 1,
                    n.len()
                ));
            }
            Err(_) if out.is_empty() => continue, // header line
            Err(_) => return Err(format!("Line {}: could not parse '{}'", line_no + 1, line)),
        }
    }
    if out.is_empty() {
        return Err("No coordinates found in file".into());
    }
    Ok(out)
}

pub fn write_coords_csv(points: &[[f32; 3]]) -> String {
    let mut s = String::with_capacity(points.len() * 32);
    for p in points {
        s.push_str(&format!("{},{},{}\n", fmt_num(p[0]), fmt_num(p[1]), fmt_num(p[2])));
    }
    s
}

/// Rescale arbitrary coordinates (already z-up) into the GIFT convention: the trunk
/// (centre of the x/y bounding box) at the origin, the lowest light at z = 0 and x/y in -1..1.
pub fn normalize_gift(points: &mut [[f32; 3]]) {
    if points.is_empty() {
        return;
    }
    let b = Bounds::of(points);
    let cx = (b.min[0] + b.max[0]) * 0.5;
    let cy = (b.min[1] + b.max[1]) * 0.5;
    let mut half = 0.0f32;
    for p in points.iter() {
        half = half.max((p[0] - cx).abs()).max((p[1] - cy).abs());
    }
    let scale = if half > 1e-9 { 1.0 / half } else { 1.0 };
    for p in points.iter_mut() {
        p[0] = (p[0] - cx) * scale;
        p[1] = (p[1] - cy) * scale;
        p[2] = (p[2] - b.min[2]) * scale;
    }
}

/// A conical spiral used before a tree has been scanned.
pub fn placeholder_positions(n: usize) -> Vec<[f32; 3]> {
    let height = 3.0f32;
    let turns = (n as f32 / 40.0).clamp(4.0, 14.0);
    (0..n)
        .map(|i| {
            let f = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
            let r = 1.0 - 0.92 * f;
            let a = f * turns * std::f32::consts::TAU;
            [r * a.cos(), r * a.sin(), f * height]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calib::{ScanPoint, ScanView};

    #[test]
    fn bundled_tree_loads() {
        let p = Project::matt_parker_2021();
        assert_eq!(p.leds.len(), 500);
        let b = p.bounds();
        assert!((b.min[0] + 1.0).abs() < 1e-6 && (b.max[0] - 1.0).abs() < 1e-6);
        assert!(b.min[2].abs() < 1e-6);
    }

    #[test]
    fn coords_csv_variants() {
        let t = "\u{feff}X,Y,Z\n0.5,-0.25,1\n[1, 2, 3]\n7 0.1 0.2 0.3\n";
        let c = parse_coords_csv(t).unwrap();
        assert_eq!(c, vec![[0.5, -0.25, 1.0], [1.0, 2.0, 3.0], [0.1, 0.2, 0.3]]);
        assert!(parse_coords_csv("1,2\n").is_err());
    }

    #[test]
    fn yaml_round_trip() {
        let mut p = Project::matt_parker_2021();
        p.leds.truncate(5);
        p.controllers.push(Controller::new("Main: strip \"A\"", "192.168.1.50", 3));
        let mut c2 = Controller::new("", "wled-top.local", 2);
        c2.protocol = Protocol::Json;
        p.controllers.push(c2);
        p.uncertain = vec![1, 3];
        p.scan = Some(ScanData {
            views: vec![ScanView {
                angle: 90.0,
                aspect: 1.5,
                label: String::new(),
                points: vec![
                    Some(ScanPoint { u: 0.25, v: 0.5, confidence: 0.9, manual: false }),
                    None,
                    Some(ScanPoint { u: 0.75, v: 0.125, confidence: 1.0, manual: true }),
                ],
            }],
        });
        let y = p.to_yaml();
        let q = Project::from_yaml(&y).unwrap();
        assert_eq!(q.controllers, p.controllers);
        assert_eq!(q.uncertain, p.uncertain);
        assert_eq!(q.scan, p.scan);
        for (a, b) in p.leds.iter().zip(&q.leds) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 1e-5);
            }
        }
        assert_eq!(q.controller_ranges(), vec![(0, 0..3), (1, 3..5)]);
        assert_eq!(q.chain_breaks(), vec![3]);
    }

    #[test]
    fn normalize() {
        let mut pts = vec![[2.0, 4.0, 10.0], [6.0, 4.0, 12.0], [4.0, 5.0, 14.0]];
        normalize_gift(&mut pts);
        assert_eq!(pts[0], [-1.0, -0.25, 0.0]);
        assert_eq!(pts[1], [1.0, -0.25, 1.0]);
        assert_eq!(pts[2], [0.0, 0.25, 2.0]);
    }

    #[test]
    fn number_format() {
        assert_eq!(fmt_num(0.5), "0.5");
        assert_eq!(fmt_num(-0.0000001), "0");
        assert_eq!(fmt_num(3.0), "3");
        assert_eq!(fmt_num(0.123456), "0.12346");
    }
}
