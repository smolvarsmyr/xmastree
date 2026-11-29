//! What is currently shown: a live script pattern, a pre-rendered GIFT CSV animation, or
//! fixed colours. Advances with wall-clock time and produces one frame per pattern frame.

use std::sync::Arc;

use xmastree_core::{FrameAnimation, Pattern, PatternEngine, Rgb, ScriptError};

pub enum Source {
    None,
    Script { engine: Box<PatternEngine>, pattern: Pattern },
    Frames(Arc<FrameAnimation>),
    Static { name: String, colors: Vec<Rgb> },
}

pub struct Playback {
    pub source: Source,
    pub playing: bool,
    /// Seconds into the animation.
    pub time: f64,
    pub speed: f32,
    pub colors: Vec<Rgb>,
    pub error: Option<ScriptError>,
    pub log: Vec<String>,
    /// Milliseconds the last script frame took.
    pub frame_ms: f32,
    /// A new frame was produced since the last call to [`Self::take_changed`].
    changed: bool,
    last_wall: Option<f64>,
    last_step_t: Option<f64>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            source: Source::None,
            playing: false,
            time: 0.0,
            speed: 1.0,
            colors: Vec::new(),
            error: None,
            log: Vec::new(),
            frame_ms: 0.0,
            changed: false,
            last_wall: None,
            last_step_t: None,
        }
    }
}

/// Upper bound when replaying a stateful pattern to seek (frames).
const MAX_REPLAY_FRAMES: usize = 3600;

impl Playback {
    pub fn name(&self) -> String {
        match &self.source {
            Source::None => "Nothing".into(),
            Source::Script { pattern, .. } => pattern.name.clone(),
            Source::Frames(a) => a.name.clone(),
            Source::Static { name, .. } => name.clone(),
        }
    }

    pub fn fps(&self) -> f32 {
        match &self.source {
            Source::Script { pattern, .. } => pattern.fps,
            Source::Frames(a) => a.fps,
            _ => 30.0,
        }
    }

    pub fn set_fps(&mut self, fps: f32) {
        let fps = fps.clamp(1.0, 120.0);
        match &mut self.source {
            Source::Script { pattern, .. } => pattern.fps = fps,
            Source::Frames(a) => Arc::make_mut(a).fps = fps,
            _ => {}
        }
    }

    /// Length used for the time slider.
    pub fn duration(&self) -> Option<f64> {
        match &self.source {
            Source::Frames(a) => Some(a.duration() as f64),
            Source::Script { pattern, .. } => Some(pattern.duration as f64),
            _ => None,
        }
    }

    pub fn is_script(&self) -> bool {
        matches!(self.source, Source::Script { .. })
    }

    pub fn has_source(&self) -> bool {
        !matches!(self.source, Source::None)
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::replace(&mut self.changed, false)
    }

    pub fn load_script(&mut self, pattern: Pattern, positions: &[[f32; 3]]) -> Result<(), ScriptError> {
        let mut engine = PatternEngine::compile(&pattern.code, positions, pattern.fps)?;
        engine.reset()?;
        engine.step(0.0, 0.0)?;
        self.colors = engine.colors();
        self.log = engine.take_log();
        self.source = Source::Script {
            engine: Box::new(engine),
            pattern,
        };
        self.time = 0.0;
        self.error = None;
        self.playing = true;
        self.last_wall = None;
        self.last_step_t = Some(0.0);
        self.changed = true;
        Ok(())
    }

    pub fn load_frames(&mut self, anim: Arc<FrameAnimation>) {
        self.colors = anim.frame(0);
        self.source = Source::Frames(anim);
        self.time = 0.0;
        self.error = None;
        self.playing = true;
        self.last_wall = None;
        self.changed = true;
    }

    pub fn set_static(&mut self, name: impl Into<String>, colors: Vec<Rgb>) {
        self.colors = colors.clone();
        self.source = Source::Static { name: name.into(), colors };
        self.playing = false;
        self.error = None;
        self.changed = true;
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn clear(&mut self, led_count: usize) {
        self.source = Source::None;
        self.colors = vec![Rgb::BLACK; led_count];
        self.playing = false;
        self.changed = true;
    }

    /// Advance with the wall clock (`now` in seconds).
    pub fn tick(&mut self, now: f64) {
        let dt = match self.last_wall {
            Some(prev) if self.playing => (now - prev).clamp(0.0, 0.25),
            _ => 0.0,
        };
        self.last_wall = Some(now);
        if !self.playing {
            return;
        }
        self.time += dt * self.speed as f64;
        self.render_current();
    }

    fn render_current(&mut self) {
        match &mut self.source {
            Source::Script { engine, pattern } => {
                let step = 1.0 / pattern.fps.max(1.0) as f64;
                let due = self.last_step_t.is_none_or(|last| self.time - last >= step - 1e-9 || self.time < last);
                if !due {
                    return;
                }
                let dt = self.last_step_t.map_or(0.0, |l| (self.time - l).max(0.0));
                let start = web_time::Instant::now();
                match engine.step(self.time, dt) {
                    Ok(()) => {
                        self.colors = engine.colors();
                        self.changed = true;
                        self.frame_ms = start.elapsed().as_secs_f32() * 1000.0;
                        let log = engine.take_log();
                        if !log.is_empty() {
                            self.log.extend(log);
                            let excess = self.log.len().saturating_sub(200);
                            self.log.drain(..excess);
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.playing = false;
                    }
                }
                self.last_step_t = Some(self.time);
            }
            Source::Frames(a) => {
                let n = a.frame_count().max(1);
                let idx = (self.time * a.fps as f64).floor() as usize;
                if idx >= n {
                    self.time = 0.0;
                }
                self.colors = a.frame(idx % n);
                self.changed = true;
            }
            Source::Static { colors, .. } => {
                if self.colors != *colors {
                    self.colors = colors.clone();
                    self.changed = true;
                }
            }
            Source::None => {}
        }
    }

    /// Jump to `t` seconds. Stateful scripts are replayed from the start.
    pub fn seek(&mut self, t: f64) {
        let t = t.max(0.0);
        if let Source::Script { engine, pattern } = &mut self.source {
            let step = 1.0 / pattern.fps.max(1.0) as f64;
            let result = (|| -> Result<(), ScriptError> {
                engine.reset()?;
                if engine.is_stateful() {
                    let frames = ((t / step) as usize).min(MAX_REPLAY_FRAMES);
                    for f in 0..=frames {
                        engine.step(f as f64 * step, if f == 0 { 0.0 } else { step })?;
                    }
                } else {
                    engine.step(t, step)?;
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.colors = engine.colors();
                    let _ = engine.take_log();
                }
                Err(e) => {
                    self.error = Some(e);
                    self.playing = false;
                }
            }
            self.last_step_t = Some(t);
        }
        self.time = t;
        if !matches!(self.source, Source::Script { .. }) {
            let was = self.playing;
            self.playing = true;
            self.render_current();
            self.playing = was;
        }
        self.changed = true;
    }

    /// Restart from t = 0.
    pub fn restart(&mut self) {
        self.seek(0.0);
        self.playing = true;
    }
}
