//! Camera calibration: find every LED in camera images and turn the 2D detections from
//! several viewing angles into 3D GIFT coordinates.
//!
//! * [`image`] — grayscale frames and simple filters.
//! * [`detect`] — locate the one lit LED in a frame by differencing against a dark frame.
//! * [`scan`] — the per-view state machine that lights LEDs one at a time.
//! * [`reconstruct`] — multi-view solve (with optional perspective correction).
//! * [`fix`] — find and repair implausible positions using neighbours along the string.
//! * [`sim`] — a virtual tree and camera for demos and tests.

pub mod detect;
pub mod fix;
pub mod image;
pub mod reconstruct;
pub mod scan;
pub mod sim;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// All views captured while scanning a tree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanData {
    #[serde(default)]
    pub views: Vec<ScanView>,
}

/// The detections from one camera position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScanView {
    /// How far the camera has moved around the tree, in degrees, counter-clockwise seen
    /// from above (equivalently: how far the tree was turned clockwise). The first view is 0.
    pub angle: f32,
    /// Camera image width divided by height.
    pub aspect: f32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Detected image position of every LED (global index), `None` if not visible.
    #[serde(default)]
    pub points: Vec<Option<ScanPoint>>,
}

impl ScanView {
    pub fn new(angle: f32, aspect: f32, led_count: usize) -> Self {
        Self {
            angle,
            aspect,
            label: String::new(),
            points: vec![None; led_count],
        }
    }

    pub fn detected(&self) -> usize {
        self.points.iter().filter(|p| p.is_some()).count()
    }

    pub fn set(&mut self, led: usize, point: Option<ScanPoint>) {
        if led >= self.points.len() {
            self.points.resize(led + 1, None);
        }
        self.points[led] = point;
    }
}

/// A detection in normalised image coordinates: `u` from left (0) to right (1), `v` from
/// top (0) to bottom (1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanPoint {
    pub u: f32,
    pub v: f32,
    /// 0..1, how sure the detector was. Manual points have confidence 1.
    pub confidence: f32,
    /// Placed or corrected by the user.
    pub manual: bool,
}

impl Serialize for ScanPoint {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.manual {
            (self.u, self.v, self.confidence, true).serialize(s)
        } else {
            (self.u, self.v, self.confidence).serialize(s)
        }
    }
}

impl<'de> Deserialize<'de> for ScanPoint {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v: Vec<serde_json::Value> = Vec::deserialize(d)?;
        let f = |i: usize| v.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
        match (f(0), f(1)) {
            (Some(u), Some(vv)) => Ok(ScanPoint {
                u,
                v: vv,
                confidence: f(2).unwrap_or(1.0),
                manual: v.get(3).and_then(|x| x.as_bool()).unwrap_or(false),
            }),
            _ => Err(serde::de::Error::custom("scan point must be [u, v, confidence]")),
        }
    }
}
