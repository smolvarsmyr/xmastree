//! Export a pattern as a Home Assistant script that plays it on the WLED controllers.
//!
//! Each frame is sent to WLED's JSON API (`/json/state`, segment `i` colours) through one
//! generic `rest_command` that is added to Home Assistant's `configuration.yaml` once (see
//! [`REST_COMMAND`]). The script turns the lights on, then sends the frames with a delay
//! between them, sending to several controllers in parallel. It suits still pictures and slow
//! animations; Home Assistant manages a few frames per second.

use crate::color::Rgb;
use crate::wled::{clean_host, json_frame_bodies, json_power_on, json_release};

/// The one-time `configuration.yaml` addition the scripts call.
pub const REST_COMMAND: &str = r#"rest_command:
  xmastree_wled:
    url: "http://{{ host }}/json/state"
    method: post
    content_type: "application/json"
    payload: "{{ payload }}"
    timeout: 5
"#;

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptOptions {
    /// Script name in Home Assistant.
    pub name: String,
    pub fps: f32,
    /// Keep looping until the script is stopped (otherwise play once).
    pub looped: bool,
}

/// One controller: its host and its LED colours for every frame.
pub struct Target {
    pub host: String,
    pub frames: Vec<Vec<Rgb>>,
}

fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// A `rest_command` call, indented by `pad` spaces.
fn call(out: &mut String, pad: usize, host: &str, payload: &str) {
    let p = " ".repeat(pad);
    out.push_str(&format!("{p}- action: rest_command.xmastree_wled\n"));
    out.push_str(&format!("{p}  data:\n"));
    out.push_str(&format!("{p}    host: {}\n", yaml_str(host)));
    // Single quotes: the JSON inside only uses double quotes.
    out.push_str(&format!("{p}    payload: '{}'\n", payload.replace('\'', "''")));
}

/// The calls that show one frame on every controller (parallel when there are several).
fn frame_steps(out: &mut String, pad: usize, targets: &[Target], frame: usize) {
    let p = " ".repeat(pad);
    let per: Vec<(String, Vec<String>)> = targets
        .iter()
        .map(|t| (clean_host(&t.host), json_frame_bodies(t.frames.get(frame).map_or(&[][..], |f| f.as_slice()))))
        .collect();
    if per.len() == 1 {
        for b in &per[0].1 {
            call(out, pad, &per[0].0, b);
        }
        return;
    }
    out.push_str(&format!("{p}- parallel:\n"));
    for (host, bodies) in &per {
        out.push_str(&format!("{p}    - sequence:\n"));
        for b in bodies {
            call(out, pad + 8, host, b);
        }
    }
}

/// Script YAML for Home Assistant's script editor (*Edit in YAML*) or `scripts.yaml`.
pub fn build(targets: &[Target], opts: &ScriptOptions) -> Result<String, String> {
    if targets.is_empty() {
        return Err("Add your WLED controllers in the Tree tab first: the script sends to their addresses".into());
    }
    let frames = targets.iter().map(|t| t.frames.len()).max().unwrap_or(0);
    if frames == 0 {
        return Err("Nothing to export".into());
    }
    let animated = frames > 1;
    let delay_ms = (1000.0 / opts.fps.clamp(0.2, 30.0)).round() as u32;
    let mut out = String::new();
    out.push_str("# Made with xmastree. Paste into Home Assistant: Settings > Automations & scenes > Scripts >\n");
    out.push_str("# + Create script > (three dots) Edit in YAML. It needs this once in configuration.yaml:\n#\n");
    for line in REST_COMMAND.lines() {
        out.push_str(&format!("#   {line}\n"));
    }
    out.push_str(&format!("alias: {}\n", yaml_str(&opts.name)));
    let what = if animated {
        format!(
            "{frames} frames at {} fps{}",
            crate::layout::fmt_num(opts.fps),
            if opts.looped { ", looping until stopped" } else { "" }
        )
    } else {
        "still picture".into()
    };
    out.push_str(&format!("description: {}\n", yaml_str(&format!("xmastree pattern: {what}"))));
    out.push_str("icon: mdi:pine-tree\n");
    // Starting the script again restarts it; stopping it stops the animation.
    out.push_str("mode: restart\n");
    out.push_str("sequence:\n");
    // WLED ignores per-LED colours in the request that switches it on, so turn on first.
    for t in targets {
        call(&mut out, 2, &clean_host(&t.host), &json_power_on(None));
    }
    if !animated {
        frame_steps(&mut out, 2, targets, 0);
        return Ok(out);
    }
    let pad = if opts.looped {
        out.push_str("  - repeat:\n");
        out.push_str("      while:\n");
        out.push_str("        - condition: template\n");
        out.push_str("          value_template: \"{{ true }}\"\n");
        out.push_str("      sequence:\n");
        8
    } else {
        2
    };
    for f in 0..frames {
        frame_steps(&mut out, pad, targets, f);
        out.push_str(&format!("{}- delay:\n{}    milliseconds: {delay_ms}\n", " ".repeat(pad), " ".repeat(pad)));
    }
    Ok(out)
}

/// A companion script that stops sending and hands the lights back to WLED's own effect.
pub fn release_script(hosts: &[String], name: &str) -> String {
    let mut out = format!("alias: {}\nicon: mdi:pine-tree-variant-outline\nmode: single\nsequence:\n", yaml_str(name));
    for h in hosts {
        call(&mut out, 2, &clean_host(h), &json_release());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(n: usize, leds: usize) -> Vec<Vec<Rgb>> {
        (0..n).map(|k| vec![Rgb::new(k as u8 * 30, 0, 0); leds]).collect()
    }

    #[test]
    fn looping_script_for_two_controllers() {
        let targets = vec![
            Target { host: "http://192.168.1.50/".into(), frames: frames(3, 10) },
            Target { host: "tree-top.local".into(), frames: frames(3, 5) },
        ];
        let y = build(&targets, &ScriptOptions { name: "Glow".into(), fps: 4.0, looped: true }).unwrap();
        assert!(y.contains("mode: restart"));
        assert_eq!(y.matches("- parallel:").count(), 3);
        assert_eq!(y.matches("milliseconds: 250").count(), 3);
        assert!(y.contains("host: \"192.168.1.50\""));
        assert!(y.contains(r#"payload: '{"on":true}'"#));
        assert!(y.contains(r#"payload: '{"seg":{"i":[0,10,"3C0000"]}}'"#));
        // Valid YAML with the structure Home Assistant expects.
        let v: serde_yaml_ng::Value = serde_yaml_ng::from_str(&y).unwrap();
        let seq = v["sequence"].as_sequence().unwrap();
        assert_eq!(seq.len(), 3); // two power-ons and the repeat
        let inner = v["sequence"][2]["repeat"]["sequence"].as_sequence().unwrap();
        assert_eq!(inner.len(), 6); // parallel + delay per frame
        let payload = inner[0]["parallel"][1]["sequence"][0]["data"]["payload"].as_str().unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(payload).is_ok());
    }

    #[test]
    fn still_picture_and_errors() {
        let t = vec![Target { host: "10.0.0.2".into(), frames: frames(1, 4) }];
        let y = build(&t, &ScriptOptions { name: "Red".into(), fps: 5.0, looped: true }).unwrap();
        assert!(!y.contains("repeat") && !y.contains("delay"));
        let v: serde_yaml_ng::Value = serde_yaml_ng::from_str(&y).unwrap();
        assert_eq!(v["sequence"].as_sequence().unwrap().len(), 2);
        assert!(build(&[], &ScriptOptions { name: "x".into(), fps: 1.0, looped: false }).is_err());
        assert!(release_script(&["10.0.0.2".into()], "Tree: WLED effects").contains("frz"));
    }
}
