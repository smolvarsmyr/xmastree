//! Native light outputs (desktop / Raspberry Pi): DDP over UDP, the WLED JSON API over HTTP
//! and the in-process simulator. The browser build has its own transport in the app crate.
//!
//! LEDs are numbered globally; each controller receives its slice of the frame.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::color::Rgb;
use crate::layout::{Project, Protocol};
use crate::wled::{
    DDP_MAX_DATA, DDP_PORT, WledInfo, clean_host, ddp_packets, host_without_port, json_frame_bodies, json_identify,
    json_power_on, json_release,
};

/// Shared LED state of the built-in simulator (global LED indices).
pub type SimLights = Arc<Mutex<Vec<Rgb>>>;

const KEEPALIVE: Duration = Duration::from_millis(1000);

pub fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(true)
        .build()
        .into()
}

fn base_url(host: &str) -> String {
    format!("http://{}", clean_host(host))
}

/// `GET /json/info` from a WLED device.
pub fn fetch_info(host: &str) -> Result<WledInfo, String> {
    let agent = http_agent(Duration::from_secs(3));
    let mut resp = agent
        .get(format!("{}/json/info", base_url(host)))
        .call()
        .map_err(|e| format!("Could not reach {host}: {e}"))?;
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    WledInfo::parse(&text)
}

/// Read a file served by WLED, e.g. `/presets.json`. A missing file reads as empty.
pub fn fetch_text(host: &str, path: &str) -> Result<String, String> {
    let agent = http_agent(Duration::from_secs(5));
    match agent.get(format!("{}{}", base_url(host), path)).call() {
        Ok(mut r) => r.body_mut().read_to_string().map_err(|e| e.to_string()),
        Err(ureq::Error::StatusCode(404)) => Ok(String::new()),
        Err(e) => Err(format!("Could not reach {host}: {e}")),
    }
}

/// `POST /json/state` with a JSON body.
pub fn post_state(host: &str, body: &str) -> Result<(), String> {
    post_with(&http_agent(Duration::from_secs(3)), &format!("{}/json/state", base_url(host)), body)
}

fn post_with(agent: &ureq::Agent, url: &str, body: &str) -> Result<(), String> {
    agent
        .post(url)
        .content_type("application/json")
        .send(body)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A WLED controller found on the local network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovered {
    pub name: String,
    /// IPv4 address (preferred) or `.local` host name.
    pub host: String,
}

/// Look for WLED controllers advertising `_wled._tcp` over mDNS for `timeout`.
pub fn discover_wled(timeout: Duration) -> Result<Vec<Discovered>, String> {
    let mdns = mdns_sd::ServiceDaemon::new().map_err(|e| format!("mDNS unavailable: {e}"))?;
    let rx = mdns.browse("_wled._tcp.local.").map_err(|e| format!("mDNS browse failed: {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut found: Vec<Discovered> = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(mdns_sd::ServiceEvent::ServiceResolved(info)) => {
                let full = info.get_fullname();
                let name = full.split("._wled").next().unwrap_or(full).to_string();
                let mut v4: Vec<_> = info.get_addresses_v4().into_iter().collect();
                v4.sort();
                let host = match v4.first() {
                    Some(ip) => ip.to_string(),
                    None => info.get_hostname().trim_end_matches('.').to_string(),
                };
                if !found.iter().any(|d| d.host == host) {
                    found.push(Discovered { name, host });
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = mdns.shutdown();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// Make a controller blink so the user can tell which one it is.
pub fn identify(host: &str) -> Result<(), String> {
    post_state(host, &json_identify())
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct LinkStatus {
    pub name: String,
    pub protocol: String,
    pub leds: usize,
    pub frames: u64,
    pub error: Option<String>,
}

struct DdpLink {
    socket: Option<UdpSocket>,
    addr: Arc<Mutex<Result<Option<SocketAddr>, String>>>,
    seq: u8,
    error: Option<String>,
}

impl DdpLink {
    fn new(host: &str) -> Self {
        let socket = UdpSocket::bind("0.0.0.0:0").ok();
        if let Some(s) = &socket {
            let _ = s.set_nonblocking(true);
        }
        let host = host_without_port(host);
        let addr = Arc::new(Mutex::new(Ok(None)));
        if let Ok(ip) = host.parse::<IpAddr>() {
            *addr.lock().unwrap() = Ok(Some(SocketAddr::new(ip, DDP_PORT)));
        } else {
            // Resolve names (e.g. wled-tree.local) off the calling thread; it can be slow.
            let slot = addr.clone();
            std::thread::spawn(move || {
                for _ in 0..20 {
                    match (host.as_str(), DDP_PORT).to_socket_addrs() {
                        Ok(it) => {
                            let all: Vec<SocketAddr> = it.collect();
                            let pick = all.iter().find(|a| a.is_ipv4()).or(all.first()).copied();
                            *slot.lock().unwrap() = Ok(pick);
                            if pick.is_some() {
                                return;
                            }
                        }
                        Err(e) => *slot.lock().unwrap() = Err(format!("Cannot resolve {host}: {e}")),
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            });
        }
        Self {
            socket,
            addr,
            seq: 0,
            error: None,
        }
    }

    fn send(&mut self, pixels: &[Rgb]) {
        let addr = match &*self.addr.lock().unwrap() {
            Ok(Some(a)) => *a,
            Ok(None) => {
                self.error = Some("Resolving host name…".into());
                return;
            }
            Err(e) => {
                self.error = Some(e.clone());
                return;
            }
        };
        let Some(socket) = &self.socket else {
            self.error = Some("Could not open a UDP socket".into());
            return;
        };
        self.seq = self.seq % 15 + 1;
        self.error = None;
        for pkt in ddp_packets(pixels, self.seq, DDP_MAX_DATA) {
            if let Err(e) = socket.send_to(&pkt, addr) {
                if e.kind() != std::io::ErrorKind::WouldBlock {
                    self.error = Some(format!("UDP send failed: {e}"));
                }
            }
        }
    }
}

struct JsonShared {
    job: Mutex<Option<(u64, Vec<Rgb>)>>,
    cv: Condvar,
    applied: AtomicU64,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
}

struct JsonLink {
    shared: Arc<JsonShared>,
    submitted: u64,
    thread: Option<JoinHandle<()>>,
}

impl JsonLink {
    fn new(host: &str) -> Self {
        let shared = Arc::new(JsonShared {
            job: Mutex::new(None),
            cv: Condvar::new(),
            applied: AtomicU64::new(0),
            error: Mutex::new(None),
            stop: AtomicBool::new(false),
        });
        let sh = shared.clone();
        let url = format!("{}/json/state", base_url(host));
        let thread = std::thread::spawn(move || json_worker(url, sh));
        Self {
            shared,
            submitted: 0,
            thread: Some(thread),
        }
    }

    fn submit(&mut self, generation: u64, pixels: Vec<Rgb>) {
        self.submitted = generation;
        *self.shared.job.lock().unwrap() = Some((generation, pixels));
        self.shared.cv.notify_one();
    }

    fn is_applied(&self) -> bool {
        self.shared.applied.load(Ordering::SeqCst) >= self.submitted
    }
}

impl Drop for JsonLink {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.cv.notify_all();
        if let Some(t) = self.thread.take() {
            // Do not wait for a request that may be timing out.
            drop(t);
        }
    }
}

fn json_worker(url: String, sh: Arc<JsonShared>) {
    let agent = http_agent(Duration::from_secs(3));
    let mut powered = false;
    loop {
        let (generation, frame) = {
            let mut job = sh.job.lock().unwrap();
            while job.is_none() && !sh.stop.load(Ordering::SeqCst) {
                job = sh.cv.wait(job).unwrap();
            }
            if sh.stop.load(Ordering::SeqCst) {
                return;
            }
            job.take().unwrap()
        };
        let mut result = Ok(());
        if !powered {
            // WLED ignores per-LED data sent in the same request that turns the light on.
            result = post_with(&agent, &url, &json_power_on(None));
            powered = result.is_ok();
        }
        if result.is_ok() {
            for body in json_frame_bodies(&frame) {
                result = post_with(&agent, &url, &body);
                if result.is_err() {
                    break;
                }
            }
        }
        match result {
            Ok(()) => {
                sh.applied.store(generation, Ordering::SeqCst);
                *sh.error.lock().unwrap() = None;
            }
            Err(e) => {
                powered = false;
                *sh.error.lock().unwrap() = Some(e);
                // Retry this frame unless a newer one arrived.
                let mut job = sh.job.lock().unwrap();
                if job.is_none() {
                    *job = Some((generation, frame));
                }
                drop(job);
                std::thread::sleep(Duration::from_millis(800));
            }
        }
    }
}

enum LinkKind {
    Ddp(DdpLink),
    Json(JsonLink),
    Sim,
}

struct Link {
    name: String,
    host: String,
    range: Range<usize>,
    kind: LinkKind,
    last: Vec<Rgb>,
    last_send: Option<Instant>,
    frames: u64,
}

/// Sends frames to every enabled controller of a project.
pub struct LightOutput {
    links: Vec<Link>,
    sim: SimLights,
    brightness: f32,
    generation: u64,
}

impl LightOutput {
    pub fn new(project: &Project, sim: Option<SimLights>) -> Self {
        let sim = sim.unwrap_or_else(|| Arc::new(Mutex::new(Vec::new())));
        let mut links = Vec::new();
        for (idx, range) in project.controller_ranges() {
            let c = &project.controllers[idx];
            let kind = if c.simulated {
                LinkKind::Sim
            } else {
                match c.protocol {
                    Protocol::Json => LinkKind::Json(JsonLink::new(&c.host)),
                    // UDP is the best choice natively; the WebSocket transport is for browsers.
                    Protocol::Auto | Protocol::Ddp | Protocol::Ws => LinkKind::Ddp(DdpLink::new(&c.host)),
                }
            };
            links.push(Link {
                name: c.display_name().to_string(),
                host: c.host.clone(),
                range,
                kind,
                last: Vec::new(),
                last_send: None,
                frames: 0,
            });
        }
        Self {
            links,
            sim,
            brightness: 1.0,
            generation: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn sim_lights(&self) -> SimLights {
        self.sim.clone()
    }

    pub fn set_brightness(&mut self, b: f32) {
        self.brightness = b.clamp(0.0, 1.0);
    }

    pub fn brightness(&self) -> f32 {
        self.brightness
    }

    /// Send a frame (global LED order). Returns a generation number for [`Self::applied`].
    pub fn send(&mut self, colors: &[Rgb]) -> u64 {
        self.generation += 1;
        let generation = self.generation;
        let b = self.brightness;
        let now = Instant::now();
        for link in &mut self.links {
            let slice: Vec<Rgb> = link
                .range
                .clone()
                .map(|i| {
                    let c = colors.get(i).copied().unwrap_or_default();
                    if b < 1.0 { c.scaled(b) } else { c }
                })
                .collect();
            let changed = slice != link.last;
            let stale = link.last_send.is_none_or(|t| now.duration_since(t) > KEEPALIVE);
            match &mut link.kind {
                LinkKind::Ddp(d) => {
                    if changed || stale {
                        d.send(&slice);
                        link.last_send = Some(now);
                        link.frames += 1;
                    }
                }
                LinkKind::Json(j) => {
                    if changed || link.last_send.is_none() {
                        j.submit(generation, slice.clone());
                        link.last_send = Some(now);
                        link.frames += 1;
                    }
                }
                LinkKind::Sim => {
                    let mut s = self.sim.lock().unwrap();
                    if s.len() < link.range.end {
                        s.resize(link.range.end, Rgb::BLACK);
                    }
                    s[link.range.clone()].copy_from_slice(&slice);
                    link.last_send = Some(now);
                    link.frames += 1;
                }
            }
            link.last = slice;
        }
        generation
    }

    /// True when every controller shows frame `generation` (or a newer one).
    pub fn applied(&self, generation: u64) -> bool {
        generation <= self.generation
            && self.links.iter().all(|l| match &l.kind {
            LinkKind::Json(j) => j.is_applied(),
            _ => true,
        })
    }

    /// Re-send the last frame to UDP controllers so WLED stays in realtime mode.
    pub fn keepalive(&mut self) {
        let now = Instant::now();
        for link in &mut self.links {
            if let LinkKind::Ddp(d) = &mut link.kind {
                if !link.last.is_empty() && link.last_send.is_some_and(|t| now.duration_since(t) > KEEPALIVE) {
                    d.send(&link.last);
                    link.last_send = Some(now);
                }
            }
        }
    }

    pub fn blackout(&mut self) {
        let n = self.links.iter().map(|l| l.range.end).max().unwrap_or(0);
        self.send(&vec![Rgb::BLACK; n]);
    }

    /// Return control to WLED's own effects (stops realtime mode, unfreezes segments).
    pub fn release(&mut self) {
        for link in &mut self.links {
            link.last.clear();
            link.last_send = None;
            if matches!(link.kind, LinkKind::Sim) {
                continue;
            }
            let host = link.host.clone();
            std::thread::spawn(move || {
                let _ = post_state(&host, &json_release());
            });
        }
    }

    pub fn status(&self) -> Vec<LinkStatus> {
        self.links
            .iter()
            .map(|l| {
                let (protocol, error) = match &l.kind {
                    LinkKind::Ddp(d) => ("DDP/UDP", d.error.clone()),
                    LinkKind::Json(j) => ("JSON/HTTP", j.shared.error.lock().unwrap().clone()),
                    LinkKind::Sim => ("simulator", None),
                };
                LinkStatus {
                    name: l.name.clone(),
                    protocol: protocol.into(),
                    leds: l.range.len(),
                    frames: l.frames,
                    error,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Controller;
    use crate::wled::parse_ddp;

    /// A tiny stand-in for a WLED controller's HTTP API.
    fn fake_wled() -> (u16, Arc<Mutex<Vec<(String, String)>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let mut body = String::new();
                let _ = std::io::Read::read_to_string(req.as_reader(), &mut body);
                let url = req.url().to_string();
                l.lock().unwrap().push((url.clone(), body));
                let reply = if url == "/json/info" {
                    r#"{"ver":"0.15.0","name":"Fake tree","leds":{"count":300,"rgbw":false},"arch":"esp32"}"#
                } else {
                    r#"{"success":true}"#
                };
                let _ = req.respond(tiny_http::Response::from_string(reply));
            }
        });
        (port, log)
    }

    #[test]
    fn json_api_against_fake_wled() {
        let (port, log) = fake_wled();
        let host = format!("127.0.0.1:{port}");
        let info = fetch_info(&host).unwrap();
        assert_eq!((info.name.as_str(), info.leds.count), ("Fake tree", 300));

        let mut project = Project::default();
        let mut c = Controller::new("json", host, 300);
        c.protocol = Protocol::Json;
        project.controllers.push(c);
        let mut out = LightOutput::new(&project, None);
        let mut frame = vec![Rgb::BLACK; 300];
        frame[42] = Rgb::WHITE;
        let g = out.send(&frame);
        let start = Instant::now();
        while !out.applied(g) {
            assert!(start.elapsed() < Duration::from_secs(5), "frame never applied");
            std::thread::sleep(Duration::from_millis(10));
        }
        let log = log.lock().unwrap().clone();
        let posts: Vec<&(String, String)> = log.iter().filter(|(u, _)| u == "/json/state").collect();
        // WLED ignores per-LED data in the request that turns it on, so that comes first.
        assert_eq!(posts[0].1, r#"{"on":true}"#);
        assert_eq!(posts[1].1, r#"{"seg":{"i":[0,42,"000000",42,"FFFFFF",43,300,"000000"]}}"#);
        assert!(out.status()[0].error.is_none());
    }

    #[test]
    fn ddp_reaches_a_local_socket_and_sim_gets_its_slice() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let port = rx.local_addr().unwrap().port();
        // DDP always targets port 4048, so point a link at our socket directly.
        let mut link = DdpLink::new("127.0.0.1");
        *link.addr.lock().unwrap() = Ok(Some(SocketAddr::from(([127, 0, 0, 1], port))));
        let px: Vec<Rgb> = (0..600).map(|i| Rgb::new(i as u8, 0, 0)).collect();
        link.send(&px);
        let mut buf = [0u8; 2000];
        let (n1, _) = rx.recv_from(&mut buf).unwrap();
        let p1 = parse_ddp(&buf[..n1]).unwrap();
        assert_eq!((p1.offset, p1.data.len(), p1.push), (0, 1440, false));
        let (n2, _) = rx.recv_from(&mut buf).unwrap();
        let p2 = parse_ddp(&buf[..n2]).unwrap();
        assert_eq!((p2.offset, p2.data.len(), p2.push), (1440, 360, true));

        let mut project = Project::default();
        project.controllers.push(Controller::simulated(3));
        project.controllers.push(Controller::simulated(2));
        let mut out = LightOutput::new(&project, None);
        let g = out.send(&[Rgb::WHITE, Rgb::BLACK, Rgb::BLACK, Rgb::new(1, 2, 3), Rgb::WHITE]);
        assert!(out.applied(g));
        assert_eq!(out.sim_lights().lock().unwrap()[3], Rgb::new(1, 2, 3));
    }
}
