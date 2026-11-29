//! Core of the xmastree toolkit: tree layouts, the pattern scripting engine, frame
//! animations, WLED protocol encoders, camera calibration and a software preview renderer.
//!
//! Everything here is platform independent (it also builds for wasm32) except the
//! `net` and `player` modules, which need the `native` feature.

pub mod animation;
pub mod calib;
pub mod color;
pub mod ha_script;
pub mod layout;
pub mod pattern;
pub mod render;
pub mod script;
pub mod wled;
pub mod wled_presets;

#[cfg(feature = "native")]
pub mod library;
#[cfg(feature = "native")]
pub mod net;
#[cfg(feature = "native")]
pub mod player;

pub use animation::FrameAnimation;
pub use color::{Color, Rgb};
pub use layout::{Controller, Project, Protocol};
pub use pattern::Pattern;
pub use script::{PatternEngine, ScriptError};
