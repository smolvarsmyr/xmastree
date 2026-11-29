//! Code editor for pattern scripts: Rhai syntax highlighting, line numbers and the line
//! with an error highlighted.

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, ScrollArea, TextBuffer, TextEdit, Ui};

const KEYWORDS: &[&str] = &[
    "fn", "let", "const", "if", "else", "for", "in", "while", "loop", "break", "continue", "return", "switch",
    "true", "false", "this", "do", "until", "throw", "try", "catch", "private", "global", "is_def_var",
];

const BUILTINS: &[&str] = &[
    "rgb", "hsv", "color", "hex", "heat", "mix", "lerp", "palette", "gradient", "set", "add", "get", "fill",
    "clear", "fade", "led", "leds", "time", "frame_number", "random", "random_int", "chance", "pick", "seed",
    "noise", "fbm", "clamp", "smoothstep", "step", "fract", "wave", "triangle", "pulse", "map", "atan2", "hypot",
    "dist", "sin", "cos", "tan", "asin", "acos", "atan", "sqrt", "exp", "ln", "log", "abs", "floor", "ceiling",
    "round", "min", "max", "sign", "print", "debug", "len", "push", "retain", "filter", "to_float", "to_int",
];

struct Palette {
    text: Color32,
    keyword: Color32,
    builtin: Color32,
    constant: Color32,
    number: Color32,
    string: Color32,
    comment: Color32,
    function: Color32,
    punct: Color32,
    error_bg: Color32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            text: Color32::from_rgb(214, 222, 235),
            keyword: Color32::from_rgb(199, 146, 234),
            builtin: Color32::from_rgb(130, 170, 255),
            constant: Color32::from_rgb(247, 140, 108),
            number: Color32::from_rgb(247, 140, 108),
            string: Color32::from_rgb(195, 232, 141),
            comment: Color32::from_rgb(110, 118, 150),
            function: Color32::from_rgb(255, 203, 107),
            punct: Color32::from_rgb(137, 221, 255),
            error_bg: Color32::from_rgba_unmultiplied(255, 70, 70, 50),
        }
    } else {
        Palette {
            text: Color32::from_rgb(36, 41, 47),
            keyword: Color32::from_rgb(130, 40, 180),
            builtin: Color32::from_rgb(20, 90, 200),
            constant: Color32::from_rgb(190, 80, 20),
            number: Color32::from_rgb(190, 80, 20),
            string: Color32::from_rgb(30, 120, 40),
            comment: Color32::from_rgb(120, 120, 130),
            function: Color32::from_rgb(150, 100, 0),
            punct: Color32::from_rgb(0, 110, 140),
            error_bg: Color32::from_rgba_unmultiplied(255, 0, 0, 40),
        }
    }
}

/// Build a highlighted layout for `code`. `error_line` is 1-based.
pub fn highlight(code: &str, error_line: Option<usize>, dark: bool, size: f32) -> LayoutJob {
    let p = palette(dark);
    let font = FontId::monospace(size);
    let mut job = LayoutJob::default();
    let bytes = code.as_bytes();
    let mut i = 0;
    let mut line = 1usize;
    let mut prev_ident: &str = "";

    let push = |job: &mut LayoutJob, text: &str, color: Color32, italics: bool, line: usize| {
        // Split at newlines so the error background follows lines exactly.
        let mut cur_line = line;
        for (k, part) in text.split_inclusive('\n').enumerate() {
            if k > 0 {
                cur_line += 1;
            }
            let background = if Some(cur_line) == error_line { p.error_bg } else { Color32::TRANSPARENT };
            job.append(
                part,
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color,
                    italics,
                    background,
                    ..Default::default()
                },
            );
        }
    };

    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        let (color, italics) = if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            (p.comment, true)
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            (p.comment, true)
        } else if c == b'"' || c == b'`' {
            i += 1;
            while i < bytes.len() && bytes[i] != c {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(bytes.len());
            (p.string, false)
        } else if c.is_ascii_digit() {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_') {
                // Stop at a range operator like 0..N
                if bytes[i] == b'.' && bytes.get(i + 1) == Some(&b'.') {
                    break;
                }
                i += 1;
            }
            (p.number, false)
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &code[start..i];
            let next = code[i..].trim_start().chars().next();
            let color = if KEYWORDS.contains(&word) {
                p.keyword
            } else if prev_ident == "fn" {
                p.function
            } else if BUILTINS.contains(&word) && next == Some('(') {
                p.builtin
            } else if word.len() > 1 && word.chars().all(|ch| ch.is_ascii_uppercase() || ch == '_' || ch.is_ascii_digit()) {
                p.constant
            } else if next == Some('(') {
                p.function
            } else {
                p.text
            };
            prev_ident = word;
            push(&mut job, word, color, false, line);
            continue;
        } else {
            // One UTF-8 character of punctuation or whitespace.
            let ch_len = code[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
            let ch = &code[start..i];
            if !ch.trim().is_empty() {
                prev_ident = "";
            }
            let color = if ch.trim().is_empty() { p.text } else { p.punct };
            push(&mut job, ch, color, false, line);
            line += ch.matches('\n').count();
            continue;
        };
        let text = &code[start..i];
        push(&mut job, text, color, italics, line);
        line += text.matches('\n').count();
    }
    if code.is_empty() {
        push(&mut job, "", p.text, false, 1);
    }
    job
}

/// A scrollable code editor with line numbers. Returns the text edit's response.
pub fn code_editor(ui: &mut Ui, code: &mut String, error_line: Option<usize>, id: &str, rows: usize) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let size = 13.0;
    let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _wrap: f32| {
        let mut job = highlight(text.as_str(), error_line, dark, size);
        job.wrap.max_width = f32::INFINITY;
        ui.painter().layout_job(job)
    };
    let lines = code.lines().count().max(1) + usize::from(code.ends_with('\n'));
    let numbers: String = (1..=lines.max(rows)).map(|n| format!("{n}\n")).collect();
    let mut resp = None;
    ScrollArea::both().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let num_job = {
                let mut j = LayoutJob::default();
                j.append(
                    numbers.trim_end(),
                    0.0,
                    TextFormat {
                        font_id: FontId::monospace(size),
                        color: ui.visuals().weak_text_color(),
                        ..Default::default()
                    },
                );
                j.halign = egui::Align::RIGHT;
                j
            };
            // Same top padding as the text edit so the numbers line up.
            ui.add_space(0.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(num_job);
            });
            let r = ui.add(
                TextEdit::multiline(code)
                    .id_salt(id)
                    .code_editor()
                    .lock_focus(true)
                    .desired_rows(rows)
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter),
            );
            resp = Some(r);
        });
    });
    resp.expect("editor shown")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_keeps_text() {
        let code = "// name: x\nfn pixel(led, t) {\n  let s = \"a\\\"b\"; hsv(0.5, 1, 1) * 2 + RED\n}\n";
        let job = highlight(code, Some(3), true, 13.0);
        assert_eq!(job.text, code);
        let job = highlight("for i in 0..N { set(i, 0x10) } ✓ é", None, false, 13.0);
        assert_eq!(job.text, "for i in 0..N { set(i, 0x10) } ✓ é");
    }
}
