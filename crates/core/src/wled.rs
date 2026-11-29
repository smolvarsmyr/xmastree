//! Encoders for the ways WLED accepts per-LED data. These are pure functions so they can
//! be shared by the native (UDP/HTTP) and browser (fetch/WebSocket) transports.
//!
//! * **DDP** (Distributed Display Protocol) on UDP port 4048 — fastest, desktop only.
//! * **DDP over WebSocket** — binary messages on `ws://host/ws`, first byte `2` selects DDP.
//!   Each message must fit in one WebSocket frame (≤ 1428 bytes on ESP32).
//! * **JSON API** — `POST /json/state` with the segment `i` property; slow but universal.

use serde::Deserialize;

use crate::color::Rgb;

pub const DDP_PORT: u16 = 4048;
/// DDP header length without the optional timecode.
pub const DDP_HEADER_LEN: usize = 10;
/// Recommended DDP payload limit (480 RGB pixels).
pub const DDP_MAX_DATA: usize = 1440;
/// Largest single WebSocket message WLED accepts on ESP32.
pub const WS_MAX_MESSAGE: usize = 1428;
/// Protocol selector byte for DDP on WLED's WebSocket.
pub const WS_PROTOCOL_DDP: u8 = 2;

const DDP_FLAGS_VER1: u8 = 0x40;
const DDP_FLAGS_PUSH: u8 = 0x01;
/// RGB, 8 bits per channel.
const DDP_TYPE_RGB24: u8 = 0x0B;
const DDP_ID_DISPLAY: u8 = 1;

/// Build the DDP packets for one frame. `seq` should cycle through 1..=15.
/// The last packet carries the PUSH flag so the frame is displayed atomically.
pub fn ddp_packets(pixels: &[Rgb], seq: u8, max_data: usize) -> Vec<Vec<u8>> {
    let max_data = (max_data / 3).max(1) * 3;
    let mut data = Vec::with_capacity(pixels.len() * 3);
    for p in pixels {
        data.extend_from_slice(&[p.r, p.g, p.b]);
    }
    if data.is_empty() {
        return Vec::new();
    }
    let chunks: Vec<&[u8]> = data.chunks(max_data).collect();
    let last = chunks.len() - 1;
    chunks
        .iter()
        .enumerate()
        .map(|(i, chunk)| {
            let offset = (i * max_data) as u32;
            let mut pkt = Vec::with_capacity(DDP_HEADER_LEN + chunk.len());
            let flags = DDP_FLAGS_VER1 | if i == last { DDP_FLAGS_PUSH } else { 0 };
            pkt.push(flags);
            pkt.push(seq & 0x0F);
            pkt.push(DDP_TYPE_RGB24);
            pkt.push(DDP_ID_DISPLAY);
            pkt.extend_from_slice(&offset.to_be_bytes());
            pkt.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
            pkt.extend_from_slice(chunk);
            pkt
        })
        .collect()
}

/// Binary WebSocket messages (protocol byte + DDP packet) for one frame.
pub fn ws_ddp_messages(pixels: &[Rgb], seq: u8) -> Vec<Vec<u8>> {
    let max_data = WS_MAX_MESSAGE - 1 - DDP_HEADER_LEN;
    ddp_packets(pixels, seq, max_data)
        .into_iter()
        .map(|p| {
            let mut m = Vec::with_capacity(p.len() + 1);
            m.push(WS_PROTOCOL_DDP);
            m.extend_from_slice(&p);
            m
        })
        .collect()
}

/// Decoded DDP packet (used by the simulator and tests).
#[derive(Clone, Debug, PartialEq)]
pub struct DdpPacket {
    pub push: bool,
    pub offset: usize,
    pub data: Vec<u8>,
}

pub fn parse_ddp(packet: &[u8]) -> Option<DdpPacket> {
    if packet.len() < DDP_HEADER_LEN || packet[0] & 0xC0 != DDP_FLAGS_VER1 {
        return None;
    }
    let has_timecode = packet[0] & 0x10 != 0;
    let header = if has_timecode { DDP_HEADER_LEN + 4 } else { DDP_HEADER_LEN };
    let offset = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]) as usize;
    let len = u16::from_be_bytes([packet[8], packet[9]]) as usize;
    let data = packet.get(header..header + len)?.to_vec();
    Some(DdpPacket {
        push: packet[0] & DDP_FLAGS_PUSH != 0,
        offset,
        data,
    })
}

/// Maximum colour entries per JSON request (WLED docs: send 256 colours at a time).
pub const JSON_MAX_COLORS: usize = 256;
/// Keep request bodies comfortably below WLED's JSON buffer.
const JSON_MAX_BYTES: usize = 3000;

/// JSON bodies (for `POST /json/state`) that set every LED of a segment.
///
/// Runs of three or more identical colours are sent as `start, stop, "RRGGBB"` ranges, so a
/// frame with a single lit LED (as used while scanning) is one tiny request.
pub fn json_frame_bodies(pixels: &[Rgb]) -> Vec<String> {
    #[derive(Clone)]
    enum Tok {
        Range(usize, usize, Rgb),
        Seq(usize, Vec<Rgb>),
    }
    let mut toks: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < pixels.len() {
        let c = pixels[i];
        let mut j = i + 1;
        while j < pixels.len() && pixels[j] == c {
            j += 1;
        }
        if j - i >= 3 {
            toks.push(Tok::Range(i, j, c));
        } else {
            match toks.last_mut() {
                Some(Tok::Seq(start, cols)) if *start + cols.len() == i => cols.extend(&pixels[i..j]),
                _ => toks.push(Tok::Seq(i, pixels[i..j].to_vec())),
            }
        }
        i = j;
    }

    let mut bodies = Vec::new();
    let mut cur = String::new();
    let mut colors_in_cur = 0usize;
    let flush = |cur: &mut String, colors: &mut usize, bodies: &mut Vec<String>| {
        if !cur.is_empty() {
            bodies.push(format!("{{\"seg\":{{\"i\":[{}]}}}}", cur));
            cur.clear();
            *colors = 0;
        }
    };
    for t in toks {
        match t {
            Tok::Range(a, b, c) => {
                let piece = format!("{},{},\"{}\"", a, b, c.to_hex());
                if colors_in_cur + 1 > JSON_MAX_COLORS || cur.len() + piece.len() + 1 > JSON_MAX_BYTES {
                    flush(&mut cur, &mut colors_in_cur, &mut bodies);
                }
                if !cur.is_empty() {
                    cur.push(',');
                }
                cur.push_str(&piece);
                colors_in_cur += 1;
            }
            Tok::Seq(start, cols) => {
                let mut idx = start;
                let mut need_index = true;
                for c in cols {
                    let hex = format!("\"{}\"", c.to_hex());
                    if colors_in_cur + 1 > JSON_MAX_COLORS || cur.len() + hex.len() + 8 > JSON_MAX_BYTES {
                        flush(&mut cur, &mut colors_in_cur, &mut bodies);
                        need_index = true;
                    }
                    if !cur.is_empty() {
                        cur.push(',');
                    }
                    if need_index {
                        cur.push_str(&idx.to_string());
                        cur.push(',');
                        need_index = false;
                    }
                    cur.push_str(&hex);
                    colors_in_cur += 1;
                    idx += 1;
                }
            }
        }
    }
    flush(&mut cur, &mut colors_in_cur, &mut bodies);
    bodies
}

/// Turn the light on, optionally setting WLED's master brightness (0–255).
pub fn json_power_on(brightness: Option<u8>) -> String {
    match brightness {
        Some(b) => format!("{{\"on\":true,\"bri\":{}}}", b),
        None => "{\"on\":true}".to_string(),
    }
}

/// Hand control back to WLED's own effects (leave realtime mode, unfreeze segment).
pub fn json_release() -> String {
    "{\"live\":false,\"seg\":{\"frz\":false}}".to_string()
}

/// Ask WLED to flash briefly so the user can identify a controller.
pub fn json_identify() -> String {
    // Effect 1 is "Blink"; the user's own state returns after they pick another effect.
    "{\"on\":true,\"seg\":{\"fx\":1,\"sx\":200,\"col\":[[255,255,255]]}}".to_string()
}

/// The parts of `GET /json/info` we use.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct WledInfo {
    #[serde(default)]
    pub ver: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub leds: WledLeds,
    #[serde(default)]
    pub live: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct WledLeds {
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub rgbw: bool,
    #[serde(default)]
    pub fps: u32,
}

impl WledInfo {
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("Unexpected reply from WLED: {e}"))
    }

    pub fn summary(&self) -> String {
        let mut s = format!("{} — WLED {} — {} LEDs", self.name, self.ver, self.leds.count);
        if !self.arch.is_empty() {
            s.push_str(&format!(" ({})", self.arch));
        }
        s
    }
}

/// Normalise a user-entered host: strip scheme and trailing path, keep `host[:port]`.
pub fn clean_host(host: &str) -> String {
    let h = host.trim();
    let h = h
        .strip_prefix("http://")
        .or_else(|| h.strip_prefix("https://"))
        .or_else(|| h.strip_prefix("ws://"))
        .unwrap_or(h);
    h.split('/').next().unwrap_or("").to_string()
}

/// Host name without any `:port` suffix (for UDP, which always uses port 4048).
pub fn host_without_port(host: &str) -> String {
    let h = clean_host(host);
    if h.starts_with('[') {
        // IPv6 literal: [::1]:80
        return h.split(']').next().unwrap_or("").trim_start_matches('[').to_string();
    }
    if h.matches(':').count() == 1 {
        h.split(':').next().unwrap_or("").to_string()
    } else {
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(n: usize) -> Vec<Rgb> {
        (0..n).map(|i| Rgb::new(i as u8, (i * 2) as u8, (i * 3) as u8)).collect()
    }

    #[test]
    fn ddp_header_and_split() {
        let pk = ddp_packets(&px(500), 3, DDP_MAX_DATA);
        assert_eq!(pk.len(), 2);
        assert_eq!(&pk[0][..10], &[0x40, 3, 0x0B, 1, 0, 0, 0, 0, 0x05, 0xA0]);
        assert_eq!(pk[1][0], 0x41);
        assert_eq!(u32::from_be_bytes([pk[1][4], pk[1][5], pk[1][6], pk[1][7]]), 1440);
        assert_eq!(pk[1].len(), 10 + 60);
        let parsed = parse_ddp(&pk[1]).unwrap();
        assert!(parsed.push);
        assert_eq!(parsed.offset, 1440);
        assert_eq!(&parsed.data[..3], &[224, 192, 160]); // pixel 480: (480%256, 960%256, 1440%256)
    }

    #[test]
    fn ws_messages_fit() {
        let m = ws_ddp_messages(&px(1000), 1);
        assert!(m.iter().all(|m| m.len() <= WS_MAX_MESSAGE && m[0] == 2));
        let total: usize = m.iter().map(|m| m.len() - 11).sum();
        assert_eq!(total, 3000);
        assert_eq!(m.last().unwrap()[1] & 1, 1);
    }

    #[test]
    fn json_single_lit_led_is_compact() {
        let mut p = vec![Rgb::BLACK; 300];
        p[42] = Rgb::WHITE;
        let b = json_frame_bodies(&p);
        assert_eq!(b, vec![r#"{"seg":{"i":[0,42,"000000",42,"FFFFFF",43,300,"000000"]}}"#]);
    }

    #[test]
    fn json_chunks_and_parses() {
        let p = px(600);
        let bodies = json_frame_bodies(&p);
        assert!(bodies.len() >= 3);
        // Re-apply the bodies the way WLED does and compare.
        let mut out = vec![Rgb::BLACK; 600];
        for b in &bodies {
            let v: serde_json::Value = serde_json::from_str(b).unwrap();
            let arr = v["seg"]["i"].as_array().unwrap();
            let (mut start, mut stop, mut set) = (0usize, 0usize, 0);
            for item in arr {
                if let Some(n) = item.as_u64() {
                    if set == 0 {
                        start = n as usize;
                    } else {
                        stop = n as usize;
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
            assert!(arr.iter().filter(|x| x.is_string()).count() <= JSON_MAX_COLORS);
        }
        assert_eq!(out, p);
    }

    #[test]
    fn hosts() {
        assert_eq!(clean_host(" http://192.168.1.4/json "), "192.168.1.4");
        assert_eq!(host_without_port("wled.local:8080"), "wled.local");
        assert_eq!(host_without_port("[fe80::1]:80"), "fe80::1");
    }

    #[test]
    fn info_parse() {
        let i = WledInfo::parse(r#"{"ver":"0.15.0","name":"Tree","leds":{"count":250,"rgbw":false},"arch":"esp32","extra":1}"#).unwrap();
        assert_eq!(i.leds.count, 250);
        assert!(i.summary().contains("250 LEDs"));
    }
}
