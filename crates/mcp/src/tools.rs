//! MCP tool definitions and their implementations.

use std::path::PathBuf;
use std::time::Instant;

use base64::Engine as _;
use serde_json::{Value, json};
use xmastree_core::animation::FrameAnimation;
use xmastree_core::layout::Bounds;
use xmastree_core::pattern::{GUIDE, slug};
use xmastree_core::render::{ViewOptions, encode_png, montage, render_view};
use xmastree_core::{Pattern, PatternEngine, Rgb, ScriptError};

use crate::host::Host;

pub struct ToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl ToolResult {
    fn text(t: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": t.into()})],
            is_error: false,
        }
    }

    fn error(t: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": t.into()})],
            is_error: true,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({"content": self.content, "isError": self.is_error})
    }
}

const COLOR_DESC: &str = "A colour: \"#rrggbb\", a name such as \"red\", \"gold\" or \"warm white\", or [r, g, b] with 0-255 values.";

fn tool(name: &str, title: &str, description: &str, schema: Value, read_only: bool) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": schema,
        "annotations": {
            "title": title,
            "readOnlyHint": read_only,
            "destructiveHint": false,
            "idempotentHint": read_only,
            "openWorldHint": false,
        }
    })
}

fn no_args() -> Value {
    json!({"type": "object", "properties": {}})
}

pub fn definitions() -> Vec<Value> {
    let color = json!({"type": ["string", "array"], "items": {"type": "number"}, "description": COLOR_DESC});
    vec![
        tool(
            "get_tree_info",
            "Get tree layout",
            "Describe the user's Christmas tree: number of LEDs, light controllers, size and coordinate \
             conventions, and optionally the 3D position of every LED. Call this before designing a pattern.",
            json!({"type": "object", "properties": {
                "include_positions": {"type": "boolean", "description": "Include [x, y, z] for every LED (3 decimals). Default false."}
            }}),
            true,
        ),
        tool(
            "get_pattern_guide",
            "Pattern scripting guide",
            "The complete reference for writing light patterns: the Rhai scripting API (fn pixel(led, t), \
             fn frame(t, dt), colours, helpers, state) with examples. Read it before writing your first pattern.",
            no_args(),
            true,
        ),
        tool(
            "preview_pattern",
            "Preview a pattern",
            "Compile a pattern and render pictures of the tree WITHOUT changing the real lights. Returns \
             compile/runtime errors with line numbers, or an image (rows = viewing angles, columns = moments \
             in time) plus statistics about each sampled frame. Use this to check and refine a pattern before \
             play_pattern.",
            json!({"type": "object", "required": ["code"], "properties": {
                "code": {"type": "string", "description": "Pattern source code (Rhai)."},
                "times": {"type": "array", "items": {"type": "number"}, "description": "Seconds to sample, up to 8. Default [0, 1, 2, 3]."},
                "views": {"type": "array", "items": {"type": "string", "enum": ["front", "right", "back", "left", "top"]}, "description": "Viewing angles, one image row each. Default [\"front\", \"right\"]."},
                "fps": {"type": "number", "description": "Frame rate used to simulate stateful patterns. Default from the code's header or 30."}
            }}),
            true,
        ),
        tool(
            "play_pattern",
            "Play a pattern on the tree",
            "Run a pattern on the real lights (and in the desktop app's 3D view when it is open). Pass `code` \
             for a new pattern or `name` to play one from the library. With save=true the pattern is also \
             stored in the user's library.",
            json!({"type": "object", "properties": {
                "code": {"type": "string", "description": "Pattern source code (Rhai)."},
                "name": {"type": "string", "description": "Name for a new pattern, or the library pattern to play when no code is given."},
                "description": {"type": "string", "description": "One sentence describing the pattern (stored in the library)."},
                "fps": {"type": "number", "description": "Frames per second (default 30)."},
                "save": {"type": "boolean", "description": "Also save to the library. Default false."}
            }}),
            false,
        ),
        tool(
            "save_pattern",
            "Save a pattern",
            "Save a pattern to the user's library (validated first) without playing it.",
            json!({"type": "object", "required": ["name", "code"], "properties": {
                "name": {"type": "string"},
                "code": {"type": "string", "description": "Pattern source code (Rhai)."},
                "description": {"type": "string"},
                "fps": {"type": "number"},
                "duration": {"type": "number", "description": "Suggested length in seconds (used for CSV export)."}
            }}),
            false,
        ),
        tool(
            "list_patterns",
            "List patterns",
            "List the patterns in the library: the user's saved patterns and the built-in examples.",
            no_args(),
            true,
        ),
        tool(
            "get_pattern",
            "Get pattern source",
            "Get the source code of a library pattern, for example to modify it.",
            json!({"type": "object", "required": ["name"], "properties": {"name": {"type": "string"}}}),
            true,
        ),
        tool(
            "set_leds",
            "Set fixed colours",
            "Show fixed colours on the tree (stops any running pattern). `all` colours every LED, `ranges` \
             colours index ranges (applied after `all`), `colors` lists one colour per LED from index 0.",
            json!({"type": "object", "properties": {
                "all": color,
                "ranges": {"type": "array", "items": {"type": "object", "required": ["from", "to", "color"], "properties": {
                    "from": {"type": "integer", "description": "First LED index."},
                    "to": {"type": "integer", "description": "Last LED index (inclusive)."},
                    "color": color
                }}},
                "colors": {"type": "array", "items": color}
            }}),
            false,
        ),
        tool(
            "set_brightness",
            "Set brightness",
            "Set the overall output brightness (0 to 1), applied on top of every pattern.",
            json!({"type": "object", "required": ["brightness"], "properties": {"brightness": {"type": "number", "minimum": 0, "maximum": 1}}}),
            false,
        ),
        tool(
            "stop",
            "Stop",
            "Stop the running pattern. mode \"off\" (default) turns the LEDs off; \"release\" hands control back to WLED's own effects.",
            json!({"type": "object", "properties": {"mode": {"type": "string", "enum": ["off", "release"]}}}),
            false,
        ),
        tool(
            "get_status",
            "Get status",
            "What is playing, recent print() output and runtime errors from the pattern, and the state of each light controller.",
            no_args(),
            true,
        ),
        tool(
            "export_csv",
            "Export as GIFT CSV",
            "Render a pattern to an animation CSV file in the GIFT format used by Matt Parker's tree project \
             (FRAME_ID,R_0,G_0,B_0,... one row per frame). Returns the file path.",
            json!({"type": "object", "properties": {
                "code": {"type": "string", "description": "Pattern source; or give `name` of a library pattern."},
                "name": {"type": "string"},
                "seconds": {"type": "number", "description": "Length (default: the pattern's duration)."},
                "fps": {"type": "number", "description": "Frame rate (default: the pattern's fps)."},
                "path": {"type": "string", "description": "Output file. Default: an exports folder in the app's data directory."}
            }}),
            false,
        ),
    ]
}

pub fn call(host: &dyn Host, name: &str, args: &Value) -> ToolResult {
    let r = match name {
        "get_tree_info" => tree_info(host, args),
        "get_pattern_guide" => Ok(ToolResult::text(GUIDE)),
        "preview_pattern" => preview(host, args),
        "play_pattern" => play(host, args),
        "save_pattern" => save(host, args),
        "list_patterns" => list(host),
        "get_pattern" => get_pattern(host, args),
        "set_leds" => set_leds(host, args),
        "set_brightness" => match args.get("brightness").and_then(Value::as_f64) {
            Some(b) => host.set_brightness(b as f32).map(ToolResult::text),
            None => Err("`brightness` (0-1) is required".to_string()),
        },
        "stop" => {
            let release = args.get("mode").and_then(Value::as_str) == Some("release");
            host.stop(release).map(ToolResult::text)
        }
        "get_status" => Ok(ToolResult::text(serde_json::to_string_pretty(&host.status()).unwrap_or_default())),
        "export_csv" => export_csv(host, args),
        other => Err(format!("Unknown tool '{other}'")),
    };
    r.unwrap_or_else(ToolResult::error)
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn tree_info(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let p = host.project();
    let positions = p.positions();
    let b = Bounds::of(&positions);
    let radius = Bounds::radius_of(&positions);
    let mut start = 0;
    let controllers: Vec<Value> = p
        .controllers
        .iter()
        .filter(|c| c.enabled)
        .map(|c| {
            let v = json!({
                "name": c.display_name(), "host": c.host, "led_count": c.led_count,
                "protocol": c.protocol.label(), "simulated": c.simulated,
                "first_led": start, "last_led": start + c.led_count.saturating_sub(1)
            });
            start += c.led_count;
            v
        })
        .collect();
    let round = |v: f32| (v * 1000.0).round() / 1000.0;
    let mut info = json!({
        "name": p.name,
        "led_count": positions.len(),
        "scanned": p.has_positions(),
        "controllers": controllers,
        "bounds": {"min": b.min.map(round), "max": b.max.map(round)},
        "HEIGHT": round(b.max[2]),
        "RADIUS": round(radius),
        "uncertain_leds": p.uncertain.len(),
        "conventions": "GIFT coordinates: z is up and starts at 0 at the lowest LED; the trunk is the line x = y = 0; \
                        x and y are scaled to about -1..1. Scripts also get led.h (height fraction 0..1), led.r \
                        (distance from trunk), led.a (angle in turns 0..1) and led.f (index fraction). LED indices \
                        follow the wiring order (controllers in order).",
    });
    if !p.has_positions() {
        info["note"] = json!("The tree has not been scanned yet; positions are a placeholder spiral cone.");
    }
    if args.get("include_positions").and_then(Value::as_bool).unwrap_or(false) {
        info["positions"] = json!(positions.iter().map(|q| q.map(round)).collect::<Vec<_>>());
    }
    Ok(ToolResult::text(serde_json::to_string_pretty(&info).unwrap_or_default()))
}

/// Source excerpt around an error line, with a caret under the column.
fn excerpt(code: &str, err: &ScriptError) -> String {
    let Some(line) = err.line else { return String::new() };
    let lines: Vec<&str> = code.lines().collect();
    let mut out = String::new();
    let from = line.saturating_sub(3);
    let to = (line + 1).min(lines.len());
    for (i, l) in lines.iter().enumerate().take(to).skip(from) {
        out.push_str(&format!("{:>4} | {}\n", i + 1, l));
        if i + 1 == line {
            if let Some(c) = err.column {
                out.push_str(&format!("     | {}^\n", " ".repeat(c.saturating_sub(1))));
            }
        }
    }
    out
}

fn script_error(code: &str, err: &ScriptError, when: &str) -> String {
    let ex = excerpt(code, err);
    if ex.is_empty() {
        format!("Pattern error {when}: {err}")
    } else {
        format!("Pattern error {when}: {err}\n\n{ex}")
    }
}

/// Compile and run a few frames to catch errors early. Returns the parsed pattern.
fn validate(host: &dyn Host, code: &str, fallback_name: &str) -> Result<Pattern, String> {
    let pattern = Pattern::from_source(code, fallback_name);
    let positions = host.project().positions();
    let mut engine =
        PatternEngine::compile(code, &positions, pattern.fps).map_err(|e| script_error(code, &e, "while compiling"))?;
    let dt = 1.0 / pattern.fps as f64;
    for f in 0..(pattern.fps as usize).max(10) {
        let t = f as f64 * dt;
        engine
            .step(t, if f == 0 { 0.0 } else { dt })
            .map_err(|e| script_error(code, &e, &format!("at t = {t:.2}s")))?;
    }
    Ok(pattern)
}

fn view_angles(name: &str) -> Option<(f32, f32)> {
    Some(match name {
        "front" => (0.0, 10.0),
        "right" => (90.0, 10.0),
        "back" => (180.0, 10.0),
        "left" => (270.0, 10.0),
        "top" => (0.0, 75.0),
        _ => return None,
    })
}

fn hue_name(c: Rgb) -> &'static str {
    let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
    if sat < 0.25 {
        return "white";
    }
    let d = max - min;
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    match h {
        h if !(0.04..0.95).contains(&h) => "red",
        h if h < 0.11 => "orange",
        h if h < 0.19 => "yellow",
        h if h < 0.45 => "green",
        h if h < 0.54 => "cyan",
        h if h < 0.72 => "blue",
        h if h < 0.83 => "purple",
        _ => "pink",
    }
}

fn frame_stats(colors: &[Rgb]) -> String {
    let n = colors.len().max(1);
    let lit: Vec<Rgb> = colors.iter().copied().filter(|c| c.luma() > 0.03).collect();
    let mean = colors.iter().map(|c| c.luma()).sum::<f32>() / n as f32;
    let mut buckets: Vec<(&str, usize)> = Vec::new();
    for c in &lit {
        let h = hue_name(*c);
        match buckets.iter_mut().find(|(k, _)| *k == h) {
            Some((_, v)) => *v += 1,
            None => buckets.push((h, 1)),
        }
    }
    buckets.sort_by(|a, b| b.1.cmp(&a.1));
    let hues: Vec<String> = buckets
        .iter()
        .take(4)
        .map(|(k, v)| format!("{k} {:.0}%", *v as f32 * 100.0 / lit.len().max(1) as f32))
        .collect();
    format!(
        "{} of {} LEDs lit, mean brightness {:.0}%{}",
        lit.len(),
        n,
        mean * 100.0,
        if hues.is_empty() { String::new() } else { format!(", colours: {}", hues.join(", ")) }
    )
}

fn preview(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let code = str_arg(args, "code").ok_or("`code` is required")?;
    let pattern = Pattern::from_source(code, "preview");
    let fps = args.get("fps").and_then(Value::as_f64).unwrap_or(pattern.fps as f64).clamp(1.0, 120.0);
    let mut times: Vec<f64> = args
        .get("times")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_else(|| vec![0.0, 1.0, 2.0, 3.0]);
    times.retain(|t| t.is_finite());
    times.iter_mut().for_each(|t| *t = t.clamp(0.0, 300.0));
    times.sort_by(|a, b| a.total_cmp(b));
    times.dedup();
    times.truncate(8);
    if times.is_empty() {
        times.push(0.0);
    }
    let views: Vec<(String, (f32, f32))> = match args.get("views").and_then(Value::as_array) {
        Some(a) => a
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|v| view_angles(v).map(|x| (v.to_string(), x)))
            .take(4)
            .collect(),
        None => vec![("front".into(), (0.0, 10.0)), ("right".into(), (90.0, 10.0))],
    };
    let views = if views.is_empty() { vec![("front".to_string(), (0.0, 10.0))] } else { views };

    let project = host.project();
    let positions = project.positions();
    let mut engine =
        PatternEngine::compile(code, &positions, fps as f32).map_err(|e| script_error(code, &e, "while compiling"))?;
    let dt = 1.0 / fps;
    let last = *times.last().unwrap();
    let total = (last * fps).round() as usize;
    let mut samples: Vec<(f64, Vec<Rgb>)> = Vec::new();
    let mut log = Vec::new();
    let start = Instant::now();
    let mut ti = 0;
    for f in 0..=total {
        let t = f as f64 * dt;
        engine
            .step(t, if f == 0 { 0.0 } else { dt })
            .map_err(|e| script_error(code, &e, &format!("at t = {t:.2}s")))?;
        log.extend(engine.take_log());
        while ti < times.len() && times[ti] <= t + 0.5 * dt {
            samples.push((times[ti], engine.colors()));
            ti += 1;
        }
    }
    let ms_per_frame = start.elapsed().as_secs_f64() * 1000.0 / (total + 1) as f64;

    let (tw, th) = (180u32, 250u32);
    let mut tiles = Vec::new();
    for (_, (az, el)) in &views {
        for (_, colors) in &samples {
            tiles.push(render_view(
                &positions,
                colors,
                &ViewOptions { width: tw, height: th, azimuth_deg: *az, elevation_deg: *el, show_unlit: true },
            ));
        }
    }
    let (img, w, h) = montage(&tiles, tw, th, samples.len() as u32);
    let png = encode_png(&img, w, h)?;

    let mut text = format!(
        "Pattern '{}' runs without errors on {} LEDs ({:.2} ms per frame{}).\n\
         Image: rows = {} view; columns = t = {}.\n",
        pattern.name,
        positions.len(),
        ms_per_frame,
        if ms_per_frame > 1000.0 / fps { format!(", too slow for {fps:.0} fps") } else { String::new() },
        views.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(" / "),
        samples.iter().map(|(t, _)| format!("{t}s")).collect::<Vec<_>>().join(", "),
    );
    for (t, colors) in &samples {
        text.push_str(&format!("t = {t}s: {}\n", frame_stats(colors)));
    }
    if samples.iter().all(|(_, c)| c.iter().all(|c| c.is_black())) {
        text.push_str("Warning: every sampled frame is completely dark.\n");
    }
    if !project.has_positions() {
        text.push_str("Note: the tree has not been scanned yet, so a placeholder cone of LEDs was used.\n");
    }
    if !log.is_empty() {
        let shown: Vec<&String> = log.iter().take(20).collect();
        text.push_str(&format!(
            "print() output ({} lines):\n{}\n",
            log.len(),
            shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
        ));
    }
    Ok(ToolResult {
        content: vec![
            json!({"type": "text", "text": text}),
            json!({"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(png), "mimeType": "image/png"}),
        ],
        is_error: false,
    })
}

fn apply_overrides(p: &mut Pattern, args: &Value) {
    if let Some(n) = str_arg(args, "name") {
        p.name = n.to_string();
    }
    if let Some(d) = str_arg(args, "description") {
        p.description = d.to_string();
    }
    if let Some(f) = args.get("fps").and_then(Value::as_f64) {
        p.fps = (f as f32).clamp(1.0, 120.0);
    }
    if let Some(d) = args.get("duration").and_then(Value::as_f64) {
        p.duration = (d as f32).clamp(0.5, 3600.0);
    }
    if p.author.is_empty() {
        p.author = "AI assistant".into();
    }
}

fn play(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let pattern = match str_arg(args, "code") {
        Some(code) => {
            // `validate` parses the metadata header; the stored body excludes it.
            let mut p = validate(host, code, "AI pattern")?;
            apply_overrides(&mut p, args);
            p
        }
        None => {
            let name = str_arg(args, "name").ok_or("Give `code` for a new pattern or `name` of a saved one")?;
            host.library().find(name).ok_or_else(|| {
                let names: Vec<String> = host.library().all().iter().map(|p| p.name.clone()).collect();
                format!("No pattern called '{name}'. Available: {}", names.join(", "))
            })?
        }
    };
    let mut msg = String::new();
    if args.get("save").and_then(Value::as_bool).unwrap_or(false) {
        let path = host.library().save(&pattern)?;
        host.pattern_saved(&pattern);
        msg.push_str(&format!("Saved to {}. ", path.display()));
    }
    msg.push_str(&host.play_pattern(pattern)?);
    Ok(ToolResult::text(msg))
}

fn save(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let code = str_arg(args, "code").ok_or("`code` is required")?;
    let name = str_arg(args, "name").ok_or("`name` is required")?;
    let mut p = validate(host, code, name)?;
    apply_overrides(&mut p, args);
    let path = host.library().save(&p)?;
    host.pattern_saved(&p);
    Ok(ToolResult::text(format!("Saved '{}' to {}", p.name, path.display())))
}

fn list(host: &dyn Host) -> Result<ToolResult, String> {
    let mut s = String::new();
    for p in host.library().all() {
        s.push_str(&format!(
            "- {}{}: {}\n",
            p.name,
            if p.builtin { " (built-in)" } else { "" },
            if p.description.is_empty() { "no description" } else { &p.description }
        ));
    }
    Ok(ToolResult::text(s))
}

fn get_pattern(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let name = str_arg(args, "name").ok_or("`name` is required")?;
    let p = host.library().find(name).ok_or_else(|| format!("No pattern called '{name}'"))?;
    Ok(ToolResult::text(p.to_source()))
}

fn parse_color(v: &Value) -> Result<Rgb, String> {
    match v {
        Value::String(s) => Rgb::parse(s).ok_or_else(|| format!("'{s}' is not a colour")),
        Value::Array(a) if a.len() >= 3 => {
            let ch = |i: usize| a[i].as_f64().map(|x| x.round().clamp(0.0, 255.0) as u8).ok_or("colour arrays need numbers");
            Ok(Rgb::new(ch(0)?, ch(1)?, ch(2)?))
        }
        other => Err(format!("{other} is not a colour. {COLOR_DESC}")),
    }
}

fn set_leds(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let n = host.project().led_count();
    let mut colors = vec![Rgb::BLACK; n];
    let mut touched = false;
    if let Some(c) = args.get("all") {
        let c = parse_color(c)?;
        colors.iter_mut().for_each(|x| *x = c);
        touched = true;
    }
    if let Some(ranges) = args.get("ranges").and_then(Value::as_array) {
        for r in ranges {
            let from = r.get("from").and_then(Value::as_u64).ok_or("each range needs `from`")? as usize;
            let to = r.get("to").and_then(Value::as_u64).ok_or("each range needs `to`")? as usize;
            let c = parse_color(r.get("color").ok_or("each range needs `color`")?)?;
            for x in colors.iter_mut().take(to.saturating_add(1).min(n)).skip(from) {
                *x = c;
            }
        }
        touched = true;
    }
    if let Some(list) = args.get("colors").and_then(Value::as_array) {
        for (i, v) in list.iter().enumerate().take(n) {
            colors[i] = parse_color(v)?;
        }
        touched = true;
    }
    if !touched {
        return Err("Give `all`, `ranges` or `colors`".into());
    }
    host.show_colors("Fixed colours".into(), colors).map(ToolResult::text)
}

fn export_csv(host: &dyn Host, args: &Value) -> Result<ToolResult, String> {
    let (code, mut pattern) = match str_arg(args, "code") {
        Some(c) => (c.to_string(), Pattern::from_source(c, "export")),
        None => {
            let name = str_arg(args, "name").ok_or("Give `code` or `name`")?;
            let p = host.library().find(name).ok_or_else(|| format!("No pattern called '{name}'"))?;
            (p.code.clone(), p)
        }
    };
    if let Some(n) = str_arg(args, "name") {
        pattern.name = n.into();
    }
    let fps = args.get("fps").and_then(Value::as_f64).map(|f| f as f32).unwrap_or(pattern.fps).clamp(1.0, 120.0);
    let seconds = args.get("seconds").and_then(Value::as_f64).map(|s| s as f32).unwrap_or(pattern.duration);
    let frames = ((seconds * fps).round() as usize).clamp(1, 36_000);
    let positions = host.project().positions();
    let mut engine =
        PatternEngine::compile(&code, &positions, fps).map_err(|e| script_error(&code, &e, "while compiling"))?;
    let mut anim = FrameAnimation::new(pattern.name.clone(), positions.len(), fps);
    let dt = 1.0 / fps as f64;
    for f in 0..frames {
        let t = f as f64 * dt;
        engine
            .step(t, if f == 0 { 0.0 } else { dt })
            .map_err(|e| script_error(&code, &e, &format!("at t = {t:.2}s")))?;
        anim.push_frame(&engine.colors());
    }
    let path = match str_arg(args, "path") {
        Some(p) => PathBuf::from(p),
        None => xmastree_core::library::data_dir().join("exports").join(format!("{}.csv", slug(&pattern.name))),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, anim.to_csv()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(ToolResult::text(format!(
        "Wrote {} frames ({seconds}s at {fps} fps, {} LEDs) to {}",
        frames,
        positions.len(),
        path.display()
    )))
}
