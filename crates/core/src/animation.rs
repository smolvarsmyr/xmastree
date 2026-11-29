//! Pre-rendered frame animations in the GIFT CSV format:
//!
//! ```text
//! FRAME_ID,R_0,G_0,B_0,R_1,G_1,B_1,...
//! 0,255,0,0,0,255,0,...
//! ```
//!
//! Files in the wild vary: the first header cell may be `FRAME` or `FRAME_ID`, there may be a
//! UTF-8 BOM, values may be floats (`25.5`) and frame ids may start at 0 or 1. The parser
//! accepts all of these and clamps values to `0..=255`.

use crate::color::Rgb;

#[derive(Clone, Debug, PartialEq)]
pub struct FrameAnimation {
    pub name: String,
    pub led_count: usize,
    /// Playback rate. GIFT files do not store it; 30 fps is the convention.
    pub fps: f32,
    /// `frame_count * led_count * 3` bytes, RGB.
    pub data: Vec<u8>,
}

/// Statistics about a parse, so the UI can warn about odd files without failing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParseReport {
    pub padded_rows: usize,
    pub truncated_rows: usize,
    pub bad_values: usize,
}

impl FrameAnimation {
    pub fn new(name: impl Into<String>, led_count: usize, fps: f32) -> Self {
        Self {
            name: name.into(),
            led_count,
            fps,
            data: Vec::new(),
        }
    }

    pub fn frame_count(&self) -> usize {
        if self.led_count == 0 {
            0
        } else {
            self.data.len() / (self.led_count * 3)
        }
    }

    pub fn duration(&self) -> f32 {
        self.frame_count() as f32 / self.fps.max(0.001)
    }

    pub fn push_frame(&mut self, colors: &[Rgb]) {
        for i in 0..self.led_count {
            let c = colors.get(i).copied().unwrap_or_default();
            self.data.extend_from_slice(&[c.r, c.g, c.b]);
        }
    }

    /// Raw RGB bytes of a frame (index wraps around).
    pub fn frame_bytes(&self, index: usize) -> &[u8] {
        let n = self.frame_count();
        if n == 0 {
            return &[];
        }
        let i = index % n;
        let len = self.led_count * 3;
        &self.data[i * len..(i + 1) * len]
    }

    pub fn frame(&self, index: usize) -> Vec<Rgb> {
        self.frame_bytes(index)
            .chunks_exact(3)
            .map(|c| Rgb::new(c[0], c[1], c[2]))
            .collect()
    }

    /// Parse GIFT CSV bytes.
    pub fn parse_csv(name: &str, bytes: &[u8]) -> Result<(Self, ParseReport), String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "File is not valid UTF-8 text".to_string())?;
        let text = text.trim_start_matches('\u{feff}');
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        let first = lines.next().ok_or("The file is empty")?;
        let mut report = ParseReport::default();

        let first_cell = first.split(',').next().unwrap_or("").trim();
        let header_is_data = first_cell.parse::<f64>().is_ok();
        let columns = first.split(',').count();
        if columns < 4 {
            return Err(format!(
                "Expected FRAME_ID followed by R,G,B columns but the first row has only {columns} columns"
            ));
        }
        let led_count = (columns - 1) / 3;
        if (columns - 1) % 3 != 0 {
            report.truncated_rows += 1;
        }
        let mut anim = FrameAnimation::new(name, led_count, 30.0);
        let row_len = led_count * 3;
        let mut row: Vec<u8> = Vec::with_capacity(row_len);

        let mut parse_row = |line: &str, anim: &mut FrameAnimation, report: &mut ParseReport| {
            row.clear();
            for cell in line.split(',').skip(1) {
                if row.len() == row_len {
                    report.truncated_rows += 1;
                    break;
                }
                let cell = cell.trim();
                let v = match cell.parse::<f32>() {
                    Ok(v) if v.is_finite() => v.round().clamp(0.0, 255.0) as u8,
                    _ => {
                        if !cell.is_empty() {
                            report.bad_values += 1;
                        }
                        0
                    }
                };
                row.push(v);
            }
            if row.len() < row_len {
                report.padded_rows += 1;
                row.resize(row_len, 0);
            }
            anim.data.extend_from_slice(&row);
        };

        if header_is_data {
            parse_row(first, &mut anim, &mut report);
        }
        for line in lines {
            parse_row(line, &mut anim, &mut report);
        }
        if anim.frame_count() == 0 {
            return Err("The file has a header but no frames".into());
        }
        Ok((anim, report))
    }

    /// Serialise as GIFT CSV (integers, `FRAME_ID` header, frames numbered from 0).
    pub fn to_csv(&self) -> String {
        let mut s = String::with_capacity(self.data.len() * 4 + 64);
        s.push_str("FRAME_ID");
        for i in 0..self.led_count {
            s.push_str(&format!(",R_{i},G_{i},B_{i}"));
        }
        s.push('\n');
        let mut buf = itoa_buf();
        for f in 0..self.frame_count() {
            s.push_str(&f.to_string());
            for &v in self.frame_bytes(f) {
                s.push(',');
                s.push_str(buf.format(v));
            }
            s.push('\n');
        }
        s
    }
}

/// Tiny integer formatter for 0..=255 to avoid allocating per value.
struct ByteFmt {
    table: Vec<String>,
}

impl ByteFmt {
    fn format(&mut self, v: u8) -> &str {
        &self.table[v as usize]
    }
}

fn itoa_buf() -> ByteFmt {
    ByteFmt {
        table: (0..=255u16).map(|v| v.to_string()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_variants() {
        let csv = "\u{feff}FRAME,R_0,G_0,B_0,R_1,G_1,B_1\n1,255.0,25.5,0,1,2,3\n2,300,-4,x,9\n";
        let (a, rep) = FrameAnimation::parse_csv("t", csv.as_bytes()).unwrap();
        assert_eq!(a.led_count, 2);
        assert_eq!(a.frame_count(), 2);
        assert_eq!(a.frame(0), vec![Rgb::new(255, 26, 0), Rgb::new(1, 2, 3)]);
        assert_eq!(a.frame(1), vec![Rgb::new(255, 0, 0), Rgb::new(9, 0, 0)]);
        assert_eq!(rep.padded_rows, 1);
        assert_eq!(rep.bad_values, 1);
    }

    #[test]
    fn round_trip() {
        let mut a = FrameAnimation::new("x", 3, 30.0);
        a.push_frame(&[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6), Rgb::new(7, 8, 9)]);
        a.push_frame(&[Rgb::new(255, 0, 0)]);
        let csv = a.to_csv();
        assert!(csv.starts_with("FRAME_ID,R_0,G_0,B_0,R_1,G_1,B_1,R_2,G_2,B_2\n0,1,2,3,4,5,6,7,8,9\n1,255,0,0,0,"));
        let (b, _) = FrameAnimation::parse_csv("x", csv.as_bytes()).unwrap();
        assert_eq!(a.data, b.data);
    }

    #[test]
    fn rejects_garbage() {
        assert!(FrameAnimation::parse_csv("x", b"").is_err());
        assert!(FrameAnimation::parse_csv("x", b"a,b\n1,2\n").is_err());
        assert!(FrameAnimation::parse_csv("x", b"FRAME_ID,R_0,G_0,B_0\n").is_err());
    }
}
