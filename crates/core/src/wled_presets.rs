//! Turn a pattern into WLED presets, so it runs on the controller by itself and can be
//! picked from Home Assistant's WLED integration (or the WLED app) with no computer running.
//!
//! WLED cannot run custom effect code, but a preset can hold per-LED colours (the segment
//! `i` property) and a playlist can step through presets. So:
//!
//! * a still picture becomes one preset;
//! * a short animation becomes one preset per frame plus a looping playlist. WLED playlists
//!   count time in tenths of a second, so at most 10 frames per second, and a controller holds
//!   at most 250 presets.
//!
//! The result is a `presets.json` file for WLED's *Settings → Security & Updates → Restore
//! presets*. That replaces all presets, so existing ones can be merged in first.

use serde_json::{Map, Value, json};

use crate::color::Rgb;

/// Highest preset id WLED accepts.
pub const MAX_PRESET_ID: u32 = 250;
/// WLED playlists step in tenths of a second.
pub const MAX_FPS: f32 = 10.0;

#[derive(Clone, Debug, PartialEq)]
pub struct PresetOptions {
    /// Name shown in WLED and Home Assistant.
    pub name: String,
    /// Id of the first preset to write. For animations this is the playlist (the one to
    /// select), followed by one preset per frame.
    pub first_id: u32,
    /// Frames per second of the animation (ignored for a single frame).
    pub fps: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresetExport {
    /// Contents for `presets.json`.
    pub json: String,
    /// The preset to select to show the pattern (the playlist for animations).
    pub select_id: u32,
    /// Ids written, inclusive.
    pub ids: (u32, u32),
    /// Frame rate actually used (WLED rounds durations to tenths of a second).
    pub fps: f32,
    pub warnings: Vec<String>,
}

/// The segment `i` array for a whole frame, with runs of one colour compressed to ranges.
pub fn led_array(pixels: &[Rgb]) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut i = 0;
    let mut next_index = usize::MAX; // where WLED will write the next bare colour
    while i < pixels.len() {
        let c = pixels[i];
        let mut j = i + 1;
        while j < pixels.len() && pixels[j] == c {
            j += 1;
        }
        if j - i >= 3 {
            out.extend([json!(i), json!(j), json!(c.to_hex())]);
            next_index = j;
        } else {
            for (k, p) in pixels.iter().enumerate().take(j).skip(i) {
                if next_index != k {
                    out.push(json!(k));
                }
                out.push(json!(p.to_hex()));
                next_index = k + 1;
            }
        }
        i = j;
    }
    Value::Array(out)
}

fn frame_preset(name: &str, pixels: &[Rgb]) -> Value {
    json!({
        "n": name,
        "on": true,
        "seg": { "id": 0, "i": led_array(pixels) }
    })
}

/// Build `presets.json` for one controller. `frames` are that controller's LED colours;
/// `existing` is the controller's current `presets.json`, to keep its presets.
pub fn build(frames: &[Vec<Rgb>], opts: &PresetOptions, existing: Option<&str>) -> Result<PresetExport, String> {
    if frames.is_empty() {
        return Err("Nothing to export".into());
    }
    let mut warnings = Vec::new();
    let animated = frames.len() > 1;
    let count = frames.len() as u32 + u32::from(animated);
    let first = opts.first_id.max(1);
    let last = first + count - 1;
    if last > MAX_PRESET_ID {
        return Err(format!(
            "{count} presets starting at id {first} would go past WLED's limit of {MAX_PRESET_ID}. \
             Use a lower first id, fewer seconds or a lower frame rate."
        ));
    }

    let mut presets: Map<String, Value> = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(m)) => m,
            _ => return Err("The controller's existing presets.json could not be read".into()),
        },
        None => Map::new(),
    };
    let taken: Vec<u32> = (first..=last)
        .filter(|id| presets.get(&id.to_string()).is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty())))
        .collect();
    if !taken.is_empty() {
        let free = (1..=MAX_PRESET_ID)
            .find(|&s| {
                s + count - 1 <= MAX_PRESET_ID
                    && (s..s + count).all(|id| presets.get(&id.to_string()).is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty())))
            })
            .map(|s| format!(" Ids {s}–{} are free.", s + count - 1))
            .unwrap_or_default();
        return Err(format!(
            "Preset ids {} are already used on this controller.{free}",
            taken.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
        ));
    }
    presets.entry("0").or_insert_with(|| json!({}));

    let (select_id, fps) = if animated {
        let tenths = (10.0 / opts.fps.clamp(0.1, MAX_FPS)).round().max(1.0) as u32;
        let fps = 10.0 / tenths as f32;
        if (fps - opts.fps).abs() > 0.01 {
            warnings.push(format!("WLED steps in tenths of a second, so the animation plays at {fps:.2} fps"));
        }
        let ids: Vec<u32> = (first + 1..=last).collect();
        for (k, (id, frame)) in ids.iter().zip(frames).enumerate() {
            presets.insert(id.to_string(), frame_preset(&format!("{} · {}", opts.name, k + 1), frame));
        }
        presets.insert(
            first.to_string(),
            json!({
                "n": opts.name,
                "on": true,
                "playlist": {
                    "ps": ids,
                    "dur": vec![tenths; ids.len()],
                    "transition": vec![0; ids.len()],
                    "repeat": 0,
                    "end": 0
                }
            }),
        );
        (first, fps)
    } else {
        presets.insert(first.to_string(), frame_preset(&opts.name, &frames[0]));
        (first, 0.0)
    };

    let json = Value::Object(presets).to_string();
    if json.len() > 300_000 {
        warnings.push(format!(
            "The presets file is {} kB. That may not fit on the controller's flash; try fewer frames.",
            json.len() / 1000
        ));
    }
    Ok(PresetExport {
        json,
        select_id,
        ids: (first, last),
        fps,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply a segment `i` array the way WLED does.
    fn apply(arr: &Value, n: usize) -> Vec<Rgb> {
        let mut out = vec![Rgb::new(9, 9, 9); n];
        let (mut start, mut stop, mut set) = (0usize, 0usize, 0);
        for item in arr.as_array().unwrap() {
            if let Some(v) = item.as_u64() {
                if set == 0 {
                    start = v as usize;
                } else {
                    stop = v as usize;
                }
                set += 1;
            } else {
                let c = Rgb::parse(item.as_str().unwrap()).unwrap();
                if set < 2 || stop <= start {
                    stop = start + 1;
                }
                while start < stop {
                    out[start] = c;
                    start += 1;
                }
                set = 0;
            }
        }
        out
    }

    #[test]
    fn led_array_round_trips() {
        let mut px: Vec<Rgb> = (0..40).map(|i| Rgb::new(i as u8 * 6, 0, 3)).collect();
        for p in px.iter_mut().skip(10).take(20) {
            *p = Rgb::new(255, 0, 0);
        }
        px[35] = px[34];
        assert_eq!(apply(&led_array(&px), 40), px);
    }

    #[test]
    fn animation_becomes_playlist() {
        let frames: Vec<Vec<Rgb>> = (0..5).map(|k| vec![Rgb::new(k * 40, 0, 0); 30]).collect();
        let opts = PresetOptions { name: "Glow".into(), first_id: 100, fps: 3.0 };
        let e = build(&frames, &opts, Some(r#"{"0":{},"1":{"n":"Mine"}}"#)).unwrap();
        let v: Value = serde_json::from_str(&e.json).unwrap();
        assert_eq!(v["1"]["n"], "Mine");
        assert_eq!(v["100"]["playlist"]["ps"], json!([101, 102, 103, 104, 105]));
        assert_eq!(v["100"]["playlist"]["dur"][0], 3);
        assert_eq!(e.ids, (100, 105));
        assert!((e.fps - 10.0 / 3.0).abs() < 1e-4);
        assert_eq!(apply(&v["103"]["seg"]["i"], 30), frames[2]);
    }

    #[test]
    fn still_and_conflicts() {
        let e = build(&[vec![Rgb::WHITE; 4]], &PresetOptions { name: "W".into(), first_id: 5, fps: 30.0 }, None).unwrap();
        assert_eq!(e.select_id, 5);
        let err = build(
            &[vec![Rgb::WHITE; 4], vec![Rgb::BLACK; 4]],
            &PresetOptions { name: "x".into(), first_id: 1, fps: 5.0 },
            Some(r#"{"2":{"n":"taken"}}"#),
        )
        .unwrap_err();
        assert!(err.contains("already used") && err.contains("3–5"), "{err}");
        let too_many = vec![vec![Rgb::WHITE; 4]; 60];
        assert!(build(&too_many, &PresetOptions { name: "x".into(), first_id: 200, fps: 5.0 }, None).is_err());
    }
}
