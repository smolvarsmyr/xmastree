//! Colour types shared by the renderer, the script engine and the light outputs.

use serde::{Deserialize, Serialize};

/// An 8-bit RGB colour, the format sent to the lights and stored in GIFT CSV files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn is_black(self) -> bool {
        self.r == 0 && self.g == 0 && self.b == 0
    }

    /// Scale by a factor in `0..=1` (used for the global output brightness).
    pub fn scaled(self, f: f32) -> Rgb {
        let s = |c: u8| (c as f32 * f).round().clamp(0.0, 255.0) as u8;
        Rgb::new(s(self.r), s(self.g), s(self.b))
    }

    /// Hex string without `#`, upper case (the format WLED's JSON API prefers).
    pub fn to_hex(self) -> String {
        format!("{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Parse `#rrggbb`, `rrggbb`, `#rgb` or a colour name.
    pub fn parse(s: &str) -> Option<Rgb> {
        let s = s.trim();
        if let Some(c) = named_color(s) {
            return Some(c);
        }
        let hex = s.strip_prefix('#').unwrap_or(s);
        let hex = hex.strip_prefix("0x").unwrap_or(hex);
        match hex.len() {
            6 => {
                let v = u32::from_str_radix(hex, 16).ok()?;
                Some(Rgb::from_u32(v))
            }
            3 => {
                let v = u32::from_str_radix(hex, 16).ok()?;
                let r = ((v >> 8) & 0xF) as u8;
                let g = ((v >> 4) & 0xF) as u8;
                let b = (v & 0xF) as u8;
                Some(Rgb::new(r * 17, g * 17, b * 17))
            }
            _ => None,
        }
    }

    pub fn from_u32(v: u32) -> Rgb {
        Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Perceived brightness in `0..=1`.
    pub fn luma(self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }
}

/// A floating point colour with channels nominally in `0..=255`.
///
/// Script code works with this type so that arithmetic (`c * 0.5`, `a + b`) does not
/// clip until the final conversion to [`Rgb`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Color {
    pub const BLACK: Color = Color::new(0.0, 0.0, 0.0);

    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    pub fn to_rgb(self) -> Rgb {
        let c = |v: f32| {
            if v.is_nan() {
                0
            } else {
                v.round().clamp(0.0, 255.0) as u8
            }
        };
        Rgb::new(c(self.r), c(self.g), c(self.b))
    }

    pub fn scale(self, f: f32) -> Color {
        Color::new(self.r * f, self.g * f, self.b * f)
    }

    pub fn add(self, o: Color) -> Color {
        Color::new(self.r + o.r, self.g + o.g, self.b + o.b)
    }

    pub fn sub(self, o: Color) -> Color {
        Color::new(self.r - o.r, self.g - o.g, self.b - o.b)
    }

    pub fn mul(self, o: Color) -> Color {
        Color::new(self.r * o.r / 255.0, self.g * o.g / 255.0, self.b * o.b / 255.0)
    }

    pub fn mix(self, o: Color, t: f32) -> Color {
        Color::new(
            self.r + (o.r - self.r) * t,
            self.g + (o.g - self.g) * t,
            self.b + (o.b - self.b) * t,
        )
    }

    pub fn max(self, o: Color) -> Color {
        Color::new(self.r.max(o.r), self.g.max(o.g), self.b.max(o.b))
    }

    /// HSV to RGB. `h` is in turns (`0..1`, wraps), `s` and `v` in `0..=1`.
    pub fn hsv(h: f32, s: f32, v: f32) -> Color {
        let h = h.rem_euclid(1.0) * 6.0;
        let s = s.clamp(0.0, 1.0);
        let v = v.max(0.0);
        let i = h.floor();
        let f = h - i;
        let p = v * (1.0 - s);
        let q = v * (1.0 - s * f);
        let t = v * (1.0 - s * (1.0 - f));
        let (r, g, b) = match i as i32 {
            0 => (v, t, p),
            1 => (q, v, p),
            2 => (p, v, t),
            3 => (p, q, v),
            4 => (t, p, v),
            _ => (v, p, q),
        };
        Color::new(r * 255.0, g * 255.0, b * 255.0)
    }

    /// Black-body style colour for a temperature in `0..=1` (black → red → orange → yellow → white).
    pub fn heat(t: f32) -> Color {
        let t = t.clamp(0.0, 1.0) * 3.0;
        let r = t.min(1.0);
        let g = (t - 1.0).clamp(0.0, 1.0);
        let b = (t - 2.0).clamp(0.0, 1.0);
        Color::new(r * 255.0, g * 255.0, b * 255.0)
    }
}

impl From<Rgb> for Color {
    fn from(c: Rgb) -> Self {
        Color::new(c.r as f32, c.g as f32, c.b as f32)
    }
}

impl From<Color> for Rgb {
    fn from(c: Color) -> Self {
        c.to_rgb()
    }
}

/// CSS-like colour names understood by [`Rgb::parse`] and the script function `color("name")`.
pub fn named_color(name: &str) -> Option<Rgb> {
    let n = name.to_ascii_lowercase().replace([' ', '_', '-'], "");
    Some(match n.as_str() {
        "black" | "off" => Rgb::new(0, 0, 0),
        "white" => Rgb::new(255, 255, 255),
        "warmwhite" => Rgb::new(255, 180, 107),
        "coolwhite" => Rgb::new(200, 220, 255),
        "red" => Rgb::new(255, 0, 0),
        "green" => Rgb::new(0, 255, 0),
        "blue" => Rgb::new(0, 0, 255),
        "yellow" => Rgb::new(255, 255, 0),
        "cyan" | "aqua" => Rgb::new(0, 255, 255),
        "magenta" | "fuchsia" => Rgb::new(255, 0, 255),
        "orange" => Rgb::new(255, 120, 0),
        "amber" => Rgb::new(255, 160, 0),
        "gold" => Rgb::new(255, 190, 40),
        "pink" => Rgb::new(255, 90, 160),
        "purple" => Rgb::new(140, 0, 255),
        "violet" => Rgb::new(180, 60, 255),
        "teal" => Rgb::new(0, 160, 140),
        "lime" => Rgb::new(160, 255, 0),
        "ice" | "iceblue" => Rgb::new(120, 200, 255),
        "silver" => Rgb::new(190, 190, 200),
        "christmasred" => Rgb::new(220, 20, 30),
        "christmasgreen" | "pine" => Rgb::new(10, 160, 40),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_colors() {
        assert_eq!(Rgb::parse("#ff8800"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(Rgb::parse("00FF00"), Some(Rgb::new(0, 255, 0)));
        assert_eq!(Rgb::parse("#f80"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(Rgb::parse("Warm White"), Some(Rgb::new(255, 180, 107)));
        assert_eq!(Rgb::parse("nope"), None);
        assert_eq!(Rgb::new(1, 171, 255).to_hex(), "01ABFF");
    }

    #[test]
    fn hsv_primaries() {
        assert_eq!(Color::hsv(0.0, 1.0, 1.0).to_rgb(), Rgb::new(255, 0, 0));
        assert_eq!(Color::hsv(1.0 / 3.0, 1.0, 1.0).to_rgb(), Rgb::new(0, 255, 0));
        assert_eq!(Color::hsv(2.0 / 3.0, 1.0, 1.0).to_rgb(), Rgb::new(0, 0, 255));
        assert_eq!(Color::hsv(1.5, 1.0, 1.0).to_rgb(), Rgb::new(0, 255, 255));
        assert_eq!(Color::hsv(-0.5, 1.0, 1.0).to_rgb(), Rgb::new(0, 255, 255));
        assert_eq!(Color::hsv(0.3, 0.0, 0.5).to_rgb(), Rgb::new(128, 128, 128));
    }

    #[test]
    fn clamps_on_output() {
        assert_eq!(Color::new(-5.0, 300.0, f32::NAN).to_rgb(), Rgb::new(0, 255, 0));
    }
}
