//! Pattern files: Rhai source with an optional metadata header of `// key: value` comments.
//!
//! ```text
//! // name: Rainbow rise
//! // description: Bands of colour climbing the tree.
//! // fps: 30
//! // duration: 10
//! fn pixel(led, t) { hsv(led.h - t * 0.25, 1.0, 1.0) }
//! ```

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// Frames per second for playback and export.
    #[serde(default = "default_fps")]
    pub fps: f32,
    /// Suggested length in seconds (used for CSV export and loop length).
    #[serde(default = "default_duration")]
    pub duration: f32,
    /// Script body without the metadata header.
    pub code: String,
    #[serde(skip)]
    pub builtin: bool,
}

fn default_fps() -> f32 {
    30.0
}

fn default_duration() -> f32 {
    10.0
}

const KEYS: [&str; 5] = ["name", "description", "author", "fps", "duration"];

impl Pattern {
    pub fn new(name: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            author: String::new(),
            fps: default_fps(),
            duration: default_duration(),
            code: code.into(),
            builtin: false,
        }
    }

    /// Parse a pattern file. Metadata comments at the top are removed from `code`.
    pub fn from_source(source: &str, fallback_name: &str) -> Self {
        let mut p = Pattern::new(fallback_name, "");
        let mut body_start = 0;
        let mut offset = 0;
        for line in source.split_inclusive('\n') {
            let trimmed = line.trim();
            let meta = trimmed.strip_prefix("//").and_then(|rest| {
                let (k, v) = rest.split_once(':')?;
                let k = k.trim().to_ascii_lowercase();
                KEYS.contains(&k.as_str()).then(|| (k, v.trim().to_string()))
            });
            match meta {
                Some((k, v)) => {
                    match k.as_str() {
                        "name" if !v.is_empty() => p.name = v,
                        "description" => p.description = v,
                        "author" => p.author = v,
                        "fps" => p.fps = v.parse().unwrap_or(p.fps),
                        "duration" => p.duration = v.trim_end_matches('s').trim().parse().unwrap_or(p.duration),
                        _ => {}
                    }
                    offset += line.len();
                    body_start = offset;
                }
                None if trimmed.is_empty() && body_start == offset && offset > 0 => {
                    // Blank line right after the header belongs to the header.
                    offset += line.len();
                    body_start = offset;
                }
                None => break,
            }
        }
        p.code = source[body_start..].to_string();
        p.fps = p.fps.clamp(1.0, 120.0);
        p.duration = p.duration.clamp(0.5, 3600.0);
        p
    }

    /// File contents with a regenerated metadata header.
    pub fn to_source(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!("// name: {}\n", one_line(&self.name)));
        if !self.description.is_empty() {
            s.push_str(&format!("// description: {}\n", one_line(&self.description)));
        }
        if !self.author.is_empty() {
            s.push_str(&format!("// author: {}\n", one_line(&self.author)));
        }
        s.push_str(&format!("// fps: {}\n", trim_float(self.fps)));
        s.push_str(&format!("// duration: {}\n\n", trim_float(self.duration)));
        s.push_str(self.code.trim_start_matches('\n'));
        if !s.ends_with('\n') {
            s.push('\n');
        }
        s
    }

    /// A safe file name derived from the pattern name.
    pub fn file_name(&self) -> String {
        format!("{}.rhai", slug(&self.name))
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

fn trim_float(v: f32) -> String {
    crate::layout::fmt_num(v)
}

/// Lower-case, dash separated, only `[a-z0-9-]`.
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    while s.ends_with('-') {
        s.pop();
    }
    if s.is_empty() { "pattern".into() } else { s }
}

macro_rules! builtin {
    ($($file:literal),* $(,)?) => {
        [$((concat!($file, ".rhai"), include_str!(concat!("../patterns/", $file, ".rhai")))),*]
    };
}

const BUILTIN: [(&str, &str); 13] = builtin![
    "rainbow-rise",
    "spinning-plane",
    "twinkle",
    "fireworks",
    "fire",
    "snowfall",
    "candy-cane",
    "rainbow-ripple",
    "plasma",
    "christmas-sparkle",
    "galaxy",
    "height-sweep",
    "string-chase",
];

/// The pattern scripting guide (Markdown), shown in the app and served to AI assistants.
pub const GUIDE: &str = include_str!("../docs/patterns.md");

/// The example patterns shipped with the app.
pub fn builtin_patterns() -> Vec<Pattern> {
    BUILTIN
        .iter()
        .map(|(file, src)| {
            let mut p = Pattern::from_source(src, file.trim_end_matches(".rhai"));
            p.builtin = true;
            p
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Project;
    use crate::script::PatternEngine;

    #[test]
    fn header_round_trip() {
        let src = "// name: Test\n// fps: 25\n// duration: 12s\n\nfn pixel(led, t) { RED }\n";
        let p = Pattern::from_source(src, "x");
        assert_eq!(p.name, "Test");
        assert_eq!(p.fps, 25.0);
        assert_eq!(p.duration, 12.0);
        assert_eq!(p.code, "fn pixel(led, t) { RED }\n");
        let again = Pattern::from_source(&p.to_source(), "y");
        assert_eq!(again.name, "Test");
        assert_eq!(again.code, p.code);
        assert_eq!(slug("  Rainbow: Rise!! 2 "), "rainbow-rise-2");
    }

    #[test]
    fn plain_comments_are_code() {
        let p = Pattern::from_source("// just a comment\nfn pixel(led, t) { RED }", "plain");
        assert_eq!(p.name, "plain");
        assert!(p.code.starts_with("// just a comment"));
    }

    #[test]
    fn guide_examples_run() {
        let tree = Project::matt_parker_2021().leds;
        let mut count = 0;
        for block in GUIDE.split("```rhai").skip(1) {
            let code = block.split("```").next().unwrap();
            if !(code.contains("fn pixel") || code.contains("fn frame")) {
                continue;
            }
            let mut e = PatternEngine::compile(code, &tree, 30.0).unwrap_or_else(|err| panic!("{err}\n{code}"));
            for f in 0..10 {
                e.step(f as f64 / 10.0, 0.1).unwrap_or_else(|err| panic!("{err}\n{code}"));
            }
            count += 1;
        }
        assert!(count >= 7, "only {count} examples found");
    }

    /// `cargo test --release -p xmastree-core bench_builtins -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_builtins() {
        let tree = Project::matt_parker_2021().leds;
        for p in builtin_patterns() {
            let mut e = PatternEngine::compile(&p.code, &tree, p.fps).unwrap();
            let start = std::time::Instant::now();
            let frames = 120;
            for f in 0..frames {
                e.step(f as f64 / 30.0, 1.0 / 30.0).unwrap();
            }
            let ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
            eprintln!("{:<20} {:6.2} ms/frame  {:>8} ops", p.name, ms, e.last_ops());
        }
    }

    #[test]
    fn builtins_compile_and_run() {
        let tree = Project::matt_parker_2021().leds;
        for p in builtin_patterns() {
            let mut e = PatternEngine::compile(&p.code, &tree, p.fps)
                .unwrap_or_else(|err| panic!("{} failed to compile: {err}", p.name));
            let mut lit_any = false;
            for f in 0..45 {
                let t = f as f64 / p.fps as f64;
                e.step(t, 1.0 / p.fps as f64).unwrap_or_else(|err| panic!("{} failed at frame {f}: {err}", p.name));
                lit_any |= e.colors().iter().any(|c| !c.is_black());
            }
            assert!(lit_any, "{} never lit anything", p.name);
            assert!(!p.description.is_empty(), "{} has no description", p.name);
        }
    }
}
