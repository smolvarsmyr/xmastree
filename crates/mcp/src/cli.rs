//! Command line interface shared by `xmastree-cli` and the desktop app (`xmastree <command>`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use xmastree_core::animation::FrameAnimation;
use xmastree_core::library::{Library, default_project_path, load_project, save_project};
use xmastree_core::player::{PlaySource, Player};
use xmastree_core::render::{ViewOptions, encode_png, montage, render_view};
use xmastree_core::{Pattern, PatternEngine, Project};

use crate::{Bridge, HeadlessHost, McpServer, run_stdio};

pub const USAGE: &str = "\
Commands:
  mcp [--tree FILE] [--standalone]
        Run the MCP server on stdin/stdout for AI assistants (Claude Desktop, Claude Code, ...).
        Tool calls go to the desktop app when it is open, otherwise straight to the lights.
  serve [--data DIR] [--port 8099] [--token T] [--mqtt-host H [--mqtt-port P] [--mqtt-user U --mqtt-password W]]
        Run the always-on player (the Home Assistant app): streams patterns to the tree,
        shows up in Home Assistant over MQTT as the 'Xmas tree' light, and accepts the tree and
        patterns from the web app on an HTTP API (also MCP at /mcp). --addon reads the
        Home Assistant app's settings and broker from the Supervisor.
  play PATTERN [--tree FILE] [--fps N] [--brightness 0-1]
        Play a library pattern (by name), a .rhai file or a GIFT animation .csv on the lights.
  preview PATTERN [--tree FILE] [--out FILE.png] [--times 0,1,2,3]
        Render pictures of a pattern without touching the lights.
  export PATTERN --out FILE.csv [--tree FILE] [--seconds S] [--fps N]
        Render a pattern to a GIFT animation CSV.
  ha-script PATTERN [--out FILE.yaml] [--seconds S --fps N | --still-at S] [--once]
        Write a Home Assistant script that plays the pattern on the tree's WLED controllers.
        See docs/home-assistant.md for the one-time configuration.yaml addition.
  wled-presets PATTERN [--out-dir DIR] [--seconds S --fps N | --still-at S] [--first-id N] [--no-merge]
        Save a pattern as WLED presets (an animation becomes a playlist, max 10 fps) that run on
        the controller and can be selected from Home Assistant. One presets.json per controller,
        including the presets already on it. See docs/home-assistant.md.
  convert INPUT OUTPUT
        Convert a tree between YAML (.yaml) and GIFT coordinate CSV (.csv).
  info [--tree FILE]
        Show the tree file and its controllers.
  patterns
        List the patterns in the library.
  wled HOST
        Show information about a WLED controller.

The tree file defaults to the one the desktop app saves:";

struct Args {
    positional: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse(args: &[String]) -> Self {
        let mut positional = Vec::new();
        let mut flags = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if let Some(name) = a.strip_prefix("--") {
                if let Some((k, v)) = name.split_once('=') {
                    flags.push((k.to_string(), Some(v.to_string())));
                } else if i + 1 < args.len() && !args[i + 1].starts_with("--") && !is_switch(name) {
                    flags.push((name.to_string(), Some(args[i + 1].clone())));
                    i += 1;
                } else {
                    flags.push((name.to_string(), None));
                }
            } else {
                positional.push(a.clone());
            }
            i += 1;
        }
        Self { positional, flags }
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.flags.iter().find(|(n, _)| n == k).and_then(|(_, v)| v.as_deref())
    }

    fn has(&self, k: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == k)
    }

    fn num(&self, k: &str) -> Result<Option<f32>, String> {
        self.get(k).map(|v| v.parse::<f32>().map_err(|_| format!("--{k} expects a number"))).transpose()
    }
}

fn is_switch(name: &str) -> bool {
    matches!(name, "standalone" | "help" | "no-merge" | "once" | "addon" | "blackout")
}

fn tree_path(args: &Args) -> PathBuf {
    args.get("tree").map(PathBuf::from).unwrap_or_else(default_project_path)
}

fn load_tree(args: &Args) -> Result<Project, String> {
    let path = tree_path(args);
    if !path.exists() && args.get("tree").is_none() {
        eprintln!(
            "note: no tree file at {} yet; using Matt Parker's 2021 tree as a placeholder",
            path.display()
        );
        return Ok(Project::matt_parker_2021());
    }
    load_project(&path)
}

/// Resolve a pattern argument: a `.rhai` file or a library name.
fn load_pattern(spec: &str) -> Result<Pattern, String> {
    let path = Path::new(spec);
    if path.extension().is_some_and(|e| e == "rhai") || path.exists() {
        let src = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {spec}: {e}"))?;
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        return Ok(Pattern::from_source(&src, &stem));
    }
    Library::default()
        .find(spec)
        .ok_or_else(|| format!("No pattern or file called '{spec}'. Try `patterns` to list them."))
}

/// Run a command. `args` excludes the program name. Returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let a = Args::parse(args);
    let cmd = a.positional.first().map(String::as_str).unwrap_or("help");
    let result = match cmd {
        "mcp" => cmd_mcp(&a),
        "serve" => cmd_serve(&a),
        "play" => cmd_play(&a),
        "preview" => cmd_preview(&a),
        "export" => cmd_export(&a),
        "convert" => cmd_convert(&a),
        "wled-presets" => cmd_wled_presets(&a),
        "ha-script" => cmd_ha_script(&a),
        "info" => cmd_info(&a),
        "patterns" => {
            for p in Library::default().all() {
                println!("{:<24} {}{}", p.name, p.description, if p.builtin { " (built-in)" } else { "" });
            }
            Ok(())
        }
        "wled" => cmd_wled(&a),
        "help" | "--help" | "-h" => {
            println!("{USAGE} {}", default_project_path().display());
            Ok(())
        }
        other => Err(format!("Unknown command '{other}'.\n\n{USAGE} {}", default_project_path().display())),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn cmd_serve(a: &Args) -> Result<(), String> {
    use crate::service::{DEFAULT_PORT, MqttConfig, ServeConfig, Service, WhenStopped, addon_config};
    let port = a.num("port")?.map(|p| p as u16).unwrap_or(DEFAULT_PORT);
    let cfg = if a.has("addon") {
        addon_config(Path::new(a.get("data").unwrap_or("/data")), port)
    } else {
        let data_dir = a.get("data").map(PathBuf::from).unwrap_or_else(xmastree_core::library::data_dir);
        ServeConfig {
            data_dir,
            port,
            token: a.get("token").map(str::to_string),
            when_stopped: if a.has("blackout") { WhenStopped::Blackout } else { WhenStopped::Release },
            mqtt: a.get("mqtt-host").map(|h| MqttConfig {
                host: h.to_string(),
                port: a.get("mqtt-port").and_then(|p| p.parse().ok()).unwrap_or(1883),
                username: a.get("mqtt-user").map(str::to_string),
                password: a.get("mqtt-password").map(str::to_string),
                discovery_prefix: a.get("discovery-prefix").unwrap_or("homeassistant").to_string(),
            }),
        }
    };
    Service::new(cfg).run()
}

fn cmd_mcp(a: &Args) -> Result<(), String> {
    let host = Arc::new(HeadlessHost::new(a.get("tree").map(PathBuf::from), None));
    let server = McpServer::new(host.clone());
    let bridge = (!a.has("standalone") && a.get("tree").is_none()).then(Bridge::default);
    eprintln!("xmastree MCP server ready on stdio (tree file: {})", tree_path(a).display());
    run_stdio(server, bridge, Some(host)).map_err(|e| e.to_string())
}

fn cmd_play(a: &Args) -> Result<(), String> {
    let spec = a.positional.get(1).ok_or("play needs a pattern name, .rhai file or .csv animation")?;
    let project = load_tree(a)?;
    if project.controller_led_count() == 0 {
        return Err("The tree file has no light controllers. Add them in the app first.".into());
    }
    let player = Player::spawn(project, None);
    if let Some(b) = a.num("brightness")? {
        player.set_brightness(b);
    }
    let source = if spec.to_ascii_lowercase().ends_with(".csv") {
        let bytes = std::fs::read(spec).map_err(|e| format!("Cannot read {spec}: {e}"))?;
        let (mut anim, report) = FrameAnimation::parse_csv(spec, &bytes)?;
        if report.padded_rows + report.truncated_rows + report.bad_values > 0 {
            eprintln!("note: {report:?}");
        }
        anim.fps = a.num("fps")?.unwrap_or(30.0);
        PlaySource::Frames(Arc::new(anim))
    } else {
        let mut p = load_pattern(spec)?;
        if let Some(f) = a.num("fps")? {
            p.fps = f;
        }
        PlaySource::Pattern(p)
    };
    player.play(source)?;
    eprintln!("Playing {spec}. Press Ctrl+C to stop.");
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let st = player.status();
        if let Some(e) = st.error {
            return Err(e);
        }
        for line in &st.log {
            eprintln!("[pattern] {line}");
        }
        for c in st.controllers.iter().filter(|c| c.error.is_some()) {
            eprintln!("{}: {}", c.name, c.error.clone().unwrap_or_default());
        }
    }
}

fn render_frames(project: &Project, pattern: &Pattern, times: &[f64]) -> Result<Vec<Vec<xmastree_core::Rgb>>, String> {
    let positions = project.positions();
    let mut engine = PatternEngine::compile(&pattern.code, &positions, pattern.fps).map_err(|e| e.to_string())?;
    let dt = 1.0 / pattern.fps as f64;
    let last = times.iter().cloned().fold(0.0, f64::max);
    let mut out = Vec::new();
    let mut ti = 0;
    for f in 0..=((last / dt).round() as usize) {
        let t = f as f64 * dt;
        engine.step(t, if f == 0 { 0.0 } else { dt }).map_err(|e| e.to_string())?;
        while ti < times.len() && times[ti] <= t + 0.5 * dt {
            out.push(engine.colors());
            ti += 1;
        }
    }
    Ok(out)
}

fn cmd_preview(a: &Args) -> Result<(), String> {
    let spec = a.positional.get(1).ok_or("preview needs a pattern")?;
    let pattern = load_pattern(spec)?;
    let project = load_tree(a)?;
    let mut times: Vec<f64> = a
        .get("times")
        .unwrap_or("0,1,2,3")
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    times.sort_by(|x, y| x.total_cmp(y));
    let frames = render_frames(&project, &pattern, &times)?;
    let positions = project.positions();
    let (tw, th) = (240, 330);
    let mut tiles = Vec::new();
    for az in [0.0, 90.0] {
        for colors in &frames {
            tiles.push(render_view(&positions, colors, &ViewOptions { width: tw, height: th, azimuth_deg: az, ..Default::default() }));
        }
    }
    let (img, w, h) = montage(&tiles, tw, th, frames.len() as u32);
    let out = a.get("out").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("{}.png", xmastree_core::pattern::slug(&pattern.name))));
    std::fs::write(&out, encode_png(&img, w, h)?).map_err(|e| e.to_string())?;
    println!("Wrote {} (rows: front, side; columns: t = {:?})", out.display(), times);
    Ok(())
}

fn cmd_export(a: &Args) -> Result<(), String> {
    let spec = a.positional.get(1).ok_or("export needs a pattern")?;
    let out = a.get("out").ok_or("export needs --out FILE.csv")?;
    let mut pattern = load_pattern(spec)?;
    if let Some(f) = a.num("fps")? {
        pattern.fps = f.clamp(1.0, 120.0);
    }
    let seconds = a.num("seconds")?.unwrap_or(pattern.duration);
    let project = load_tree(a)?;
    let n = ((seconds * pattern.fps).round() as usize).max(1);
    let times: Vec<f64> = (0..n).map(|f| f as f64 / pattern.fps as f64).collect();
    let frames = render_frames(&project, &pattern, &times)?;
    let mut anim = FrameAnimation::new(pattern.name.clone(), project.positions().len(), pattern.fps);
    for f in &frames {
        anim.push_frame(f);
    }
    std::fs::write(out, anim.to_csv()).map_err(|e| e.to_string())?;
    println!("Wrote {} frames to {out}", frames.len());
    Ok(())
}

fn export_times(a: &Args, fps: f32) -> Result<Vec<f64>, String> {
    Ok(match a.num("still-at")? {
        Some(t) => vec![t as f64],
        None => {
            let n = ((a.num("seconds")?.unwrap_or(6.0) * fps).round() as usize).max(1);
            (0..n).map(|k| k as f64 / fps as f64).collect()
        }
    })
}

fn cmd_ha_script(a: &Args) -> Result<(), String> {
    use xmastree_core::ha_script::{ScriptOptions, Target, build};
    let spec = a.positional.get(1).ok_or("ha-script needs a pattern")?;
    let pattern = load_pattern(spec)?;
    let project = load_tree(a)?;
    let fps = a.num("fps")?.unwrap_or(5.0);
    let frames = xmastree_core::script::render_frames(&pattern.code, &project.positions(), pattern.fps, &export_times(a, fps)?)
        .map_err(|e| e.to_string())?;
    let targets: Vec<Target> = project
        .controller_ranges()
        .into_iter()
        .filter(|(i, _)| !project.controllers[*i].simulated)
        .map(|(i, r)| Target {
            host: project.controllers[i].host.clone(),
            frames: frames.iter().map(|f| r.clone().map(|k| f.get(k).copied().unwrap_or_default()).collect()).collect(),
        })
        .collect();
    let yaml = build(&targets, &ScriptOptions { name: format!("Tree: {}", pattern.name), fps, looped: !a.has("once") })?;
    let out = a
        .get("out")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("{}-home-assistant-script.yaml", xmastree_core::pattern::slug(&pattern.name))));
    std::fs::write(&out, &yaml).map_err(|e| e.to_string())?;
    println!("Wrote {} ({} kB). Paste it into a new Home Assistant script (Edit in YAML).", out.display(), yaml.len() / 1000);
    Ok(())
}

fn cmd_wled_presets(a: &Args) -> Result<(), String> {
    use xmastree_core::wled_presets::{PresetOptions, build};
    let spec = a.positional.get(1).ok_or("wled-presets needs a pattern")?;
    let pattern = load_pattern(spec)?;
    let project = load_tree(a)?;
    let dir = PathBuf::from(a.get("out-dir").unwrap_or("."));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let fps = a.num("fps")?.unwrap_or(5.0);
    let times: Vec<f64> = match a.num("still-at")? {
        Some(t) => vec![t as f64],
        None => {
            let n = ((a.num("seconds")?.unwrap_or(6.0) * fps).round() as usize).max(1);
            (0..n).map(|k| k as f64 / fps as f64).collect()
        }
    };
    let frames = xmastree_core::script::render_frames(&pattern.code, &project.positions(), pattern.fps, &times)
        .map_err(|e| e.to_string())?;
    let opts = PresetOptions {
        name: pattern.name.clone(),
        first_id: a.num("first-id")?.map(|v| v as u32).unwrap_or(100),
        fps,
    };
    let slug = xmastree_core::pattern::slug(&pattern.name);
    let mut targets: Vec<(String, Option<String>, std::ops::Range<usize>)> = project
        .controller_ranges()
        .into_iter()
        .filter(|(i, _)| !project.controllers[*i].simulated)
        .map(|(i, r)| (project.controllers[i].display_name().to_string(), Some(project.controllers[i].host.clone()), r))
        .collect();
    if targets.is_empty() {
        targets.push(("tree".into(), None, 0..project.positions().len()));
    }
    for (name, host, range) in targets {
        let existing = match (&host, a.has("no-merge")) {
            (Some(h), false) => Some(xmastree_core::net::fetch_text(h, "/presets.json").map_err(|e| {
                format!("{e} (use --no-merge to export only the new presets)")
            })?),
            _ => None,
        };
        let slices: Vec<Vec<xmastree_core::Rgb>> =
            frames.iter().map(|f| range.clone().map(|i| f.get(i).copied().unwrap_or_default()).collect()).collect();
        let out = build(&slices, &opts, existing.as_deref()).map_err(|e| format!("{name}: {e}"))?;
        let file = dir.join(format!("{slug}-{}-presets.json", xmastree_core::pattern::slug(&name)));
        std::fs::write(&file, &out.json).map_err(|e| e.to_string())?;
        println!(
            "{}: wrote {} (presets {}–{}, select {}{})",
            name,
            file.display(),
            out.ids.0,
            out.ids.1,
            out.select_id,
            if existing.is_some() { ", existing presets kept" } else { "" }
        );
        for w in out.warnings {
            eprintln!("note: {w}");
        }
    }
    Ok(())
}

fn cmd_convert(a: &Args) -> Result<(), String> {
    let input = a.positional.get(1).ok_or("convert needs INPUT and OUTPUT")?;
    let output = a.positional.get(2).ok_or("convert needs INPUT and OUTPUT")?;
    let project = load_project(Path::new(input))?;
    save_project(Path::new(output), &project)?;
    println!("Converted {} LEDs: {input} -> {output}", project.leds.len());
    Ok(())
}

fn cmd_info(a: &Args) -> Result<(), String> {
    let path = tree_path(a);
    let project = load_tree(a)?;
    println!("Tree file: {}", path.display());
    println!("Name: {}", project.name);
    println!("LEDs with positions: {}{}", project.leds.len(), if project.has_positions() { "" } else { " (not scanned yet)" });
    let b = project.bounds();
    println!("Bounds: x {:.2}..{:.2}, y {:.2}..{:.2}, z {:.2}..{:.2}", b.min[0], b.max[0], b.min[1], b.max[1], b.min[2], b.max[2]);
    if !project.uncertain.is_empty() {
        println!("Uncertain positions: {} LEDs", project.uncertain.len());
    }
    for (idx, range) in project.controller_ranges() {
        let c = &project.controllers[idx];
        println!(
            "Controller '{}': {} ({}), LEDs {}..{}",
            c.display_name(),
            c.host,
            c.protocol.label(),
            range.start,
            range.end.saturating_sub(1)
        );
    }
    Ok(())
}

fn cmd_wled(a: &Args) -> Result<(), String> {
    let host = a.positional.get(1).ok_or("wled needs a HOST")?;
    let info = xmastree_core::net::fetch_info(host)?;
    println!("{}", info.summary());
    Ok(())
}
