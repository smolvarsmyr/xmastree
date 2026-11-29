//! A background thread that plays patterns or frame animations to the lights at a steady
//! frame rate. Used by the headless MCP server and the command line tool.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::animation::FrameAnimation;
use crate::color::Rgb;
use crate::layout::Project;
use crate::net::{LightOutput, LinkStatus, SimLights};
use crate::pattern::Pattern;
use crate::script::PatternEngine;

pub enum PlaySource {
    Pattern(Pattern),
    Frames(Arc<FrameAnimation>),
    Solid { name: String, colors: Vec<Rgb> },
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PlayerStatus {
    /// Name of what is playing, if anything.
    pub playing: Option<String>,
    pub fps: f32,
    pub frames: u64,
    pub seconds: f64,
    pub error: Option<String>,
    /// Recent `print()` output of the playing pattern.
    pub log: Vec<String>,
    pub brightness: f32,
    pub controllers: Vec<LinkStatus>,
}

enum Cmd {
    Play(PlaySource, Sender<Result<(), String>>),
    Stop { release: bool },
    Project(Box<Project>),
    Brightness(f32),
    Quit,
}

enum Running {
    Script {
        engine: Box<PatternEngine>,
        name: String,
        fps: f32,
        last_t: f64,
    },
    Frames(Arc<FrameAnimation>),
    Solid(String, Vec<Rgb>),
}

pub struct Player {
    tx: Sender<Cmd>,
    status: Arc<Mutex<PlayerStatus>>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn spawn(project: Project, sim: Option<SimLights>) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(PlayerStatus {
            brightness: 1.0,
            ..Default::default()
        }));
        let st = status.clone();
        let thread = std::thread::Builder::new()
            .name("xmastree-player".into())
            .spawn(move || player_loop(project, sim, rx, st))
            .expect("spawn player thread");
        Self {
            tx,
            status,
            thread: Some(thread),
        }
    }

    /// Start playing. For patterns this waits until the script compiled and rendered its
    /// first frame, so errors are reported to the caller.
    pub fn play(&self, src: PlaySource) -> Result<(), String> {
        let (rtx, rrx) = mpsc::channel();
        self.tx.send(Cmd::Play(src, rtx)).map_err(|_| "player stopped".to_string())?;
        rrx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "Timed out starting playback".to_string())?
    }

    pub fn stop(&self, release: bool) {
        let _ = self.tx.send(Cmd::Stop { release });
    }

    pub fn set_project(&self, project: Project) {
        let _ = self.tx.send(Cmd::Project(Box::new(project)));
    }

    pub fn set_brightness(&self, b: f32) {
        let _ = self.tx.send(Cmd::Brightness(b));
    }

    pub fn status(&self) -> PlayerStatus {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn start(src: PlaySource, positions: &[[f32; 3]]) -> Result<Running, String> {
    Ok(match src {
        PlaySource::Pattern(p) => {
            let mut engine = PatternEngine::compile(&p.code, positions, p.fps).map_err(|e| e.to_string())?;
            engine.reset().map_err(|e| e.to_string())?;
            engine.step(0.0, 0.0).map_err(|e| e.to_string())?;
            Running::Script {
                engine: Box::new(engine),
                name: p.name,
                fps: p.fps,
                last_t: 0.0,
            }
        }
        PlaySource::Frames(a) => {
            if a.frame_count() == 0 {
                return Err("The animation has no frames".into());
            }
            Running::Frames(a)
        }
        PlaySource::Solid { name, colors } => Running::Solid(name, colors),
    })
}

fn player_loop(mut project: Project, sim: Option<SimLights>, rx: Receiver<Cmd>, status: Arc<Mutex<PlayerStatus>>) {
    let mut output = LightOutput::new(&project, sim.clone());
    let mut positions = project.positions();
    let mut running: Option<Running> = None;
    let mut started = Instant::now();
    let mut next_frame = Instant::now();
    let mut frames: u64 = 0;
    let mut last_status = Instant::now();

    loop {
        let now = Instant::now();
        let wait = if running.is_some() {
            next_frame.saturating_duration_since(now)
        } else {
            Duration::from_millis(300)
        };
        match rx.recv_timeout(wait) {
            Ok(Cmd::Play(src, reply)) => {
                match start(src, &positions) {
                    Ok(r) => {
                        let (name, fps) = match &r {
                            Running::Script { name, fps, .. } => (name.clone(), *fps),
                            Running::Frames(a) => (a.name.clone(), a.fps),
                            Running::Solid(n, _) => (n.clone(), 0.0),
                        };
                        {
                            let mut s = status.lock().unwrap();
                            s.playing = Some(name);
                            s.fps = fps;
                            s.error = None;
                            s.log.clear();
                        }
                        running = Some(r);
                        started = Instant::now();
                        next_frame = started;
                        frames = 0;
                        let _ = reply.send(Ok(()));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Ok(Cmd::Stop { release }) => {
                running = None;
                if release {
                    output.release();
                } else {
                    output.blackout();
                }
                status.lock().unwrap().playing = None;
            }
            Ok(Cmd::Project(p)) => {
                project = *p;
                let b = output.brightness();
                output = LightOutput::new(&project, sim.clone());
                output.set_brightness(b);
                positions = project.positions();
                // Patterns depend on the positions; restart them.
                running = None;
                status.lock().unwrap().playing = None;
            }
            Ok(Cmd::Brightness(b)) => {
                output.set_brightness(b);
                status.lock().unwrap().brightness = output.brightness();
            }
            Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let now = Instant::now();
        let mut failed: Option<String> = None;
        match &mut running {
            Some(Running::Script { engine, fps, last_t, .. }) if now >= next_frame => {
                let t = now.duration_since(started).as_secs_f64();
                let dt = (t - *last_t).max(0.0);
                match engine.step(t, dt) {
                    Ok(()) => {
                        output.send(&engine.colors());
                        let log = engine.take_log();
                        if !log.is_empty() {
                            let mut s = status.lock().unwrap();
                            s.log.extend(log);
                            let excess = s.log.len().saturating_sub(50);
                            s.log.drain(..excess);
                        }
                    }
                    Err(e) => failed = Some(e.to_string()),
                }
                *last_t = t;
                frames += 1;
                next_frame += Duration::from_secs_f64(1.0 / fps.max(1.0) as f64);
            }
            Some(Running::Frames(a)) if now >= next_frame => {
                let idx = (now.duration_since(started).as_secs_f64() * a.fps as f64) as usize;
                output.send(&a.frame(idx));
                frames += 1;
                next_frame += Duration::from_secs_f64(1.0 / a.fps.max(1.0) as f64);
            }
            Some(Running::Solid(_, colors)) if frames == 0 => {
                output.send(colors);
                frames = 1;
                next_frame = now + Duration::from_millis(500);
            }
            Some(Running::Solid(..)) => {
                output.keepalive();
                next_frame = now + Duration::from_millis(500);
            }
            None => output.keepalive(),
            _ => {}
        }
        if next_frame + Duration::from_secs(1) < now {
            next_frame = now; // fell behind; do not try to catch up
        }
        if let Some(e) = failed {
            running = None;
            let mut s = status.lock().unwrap();
            s.error = Some(e);
            s.playing = None;
        }
        if now.duration_since(last_status) > Duration::from_millis(250) {
            last_status = now;
            let mut s = status.lock().unwrap();
            s.frames = frames;
            s.seconds = if running.is_some() { now.duration_since(started).as_secs_f64() } else { 0.0 };
            s.controllers = output.status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Controller;

    #[test]
    fn plays_pattern_into_simulator() {
        let mut project = Project::matt_parker_2021();
        project.controllers.push(Controller::simulated(500));
        let sim: SimLights = Arc::new(Mutex::new(vec![Rgb::BLACK; 500]));
        let player = Player::spawn(project, Some(sim.clone()));
        player
            .play(PlaySource::Pattern(Pattern::new("red", "fn pixel(led, t) { RED }")))
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(sim.lock().unwrap().iter().all(|c| *c == Rgb::new(255, 0, 0)));
        let err = player.play(PlaySource::Pattern(Pattern::new("bad", "fn pixel(led, t) { nope( }")));
        assert!(err.is_err());
        player.stop(false);
        std::thread::sleep(Duration::from_millis(100));
        assert!(sim.lock().unwrap().iter().all(|c| c.is_black()));
        assert!(player.status().playing.is_none());
    }
}
