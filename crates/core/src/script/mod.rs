//! Pattern scripts: small programs in the [Rhai](https://rhai.rs) language that compute LED
//! colours from each light's 3D position and the time.
//!
//! A script defines `fn pixel(led, t)` (called for every LED, returns a colour) and/or
//! `fn frame(t, dt)` (called once per frame, sets LEDs with `set(i, colour)`), plus an
//! optional `fn setup()`. Inside these functions `this` is a persistent object map for
//! state, and top-level `let`/`const` values are visible as read-only constants.
//! See `docs/patterns.md` (also served to AI assistants over MCP) for the full API.

pub mod noise;

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use rhai::{
    Array, CallFnOptions, Dynamic, Engine, EvalAltResult, FLOAT, INT, ImmutableString, OptimizationLevel,
    Position, Scope, AST,
};

use crate::color::{Color, Rgb};

/// Script-facing view of one LED.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Led {
    /// Global index.
    pub i: INT,
    pub x: FLOAT,
    pub y: FLOAT,
    pub z: FLOAT,
    /// Height as a fraction of the tree height, `0..=1`.
    pub h: FLOAT,
    /// Distance from the trunk axis.
    pub r: FLOAT,
    /// Angle around the trunk in turns, `0..1` (0 = +x axis, 0.25 = +y axis).
    pub a: FLOAT,
    /// Index as a fraction, `0..=1` along the string.
    pub f: FLOAT,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.column) {
            (Some(l), Some(c)) => write!(f, "line {l}, column {c}: {}", self.message),
            (Some(l), None) => write!(f, "line {l}: {}", self.message),
            _ => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for ScriptError {}

impl ScriptError {
    fn plain(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            line: None,
            column: None,
        }
    }
}

/// Helper functions merged into every script. `__put` stores a pixel() result.
const PRELUDE: &str = "
fn __xmas_pixels1(n) { for i in 0..n { __put(i, this.pixel(led(i))); } }
fn __xmas_pixels2(n, t) { for i in 0..n { __put(i, this.pixel(led(i), t)); } }
";

/// Default operation budget for one rendered frame (all hooks and all LEDs together).
pub const DEFAULT_FRAME_BUDGET: u64 = 8_000_000;
/// Budget for top-level code and `setup()`.
const SETUP_BUDGET: u64 = 30_000_000;
const MAX_LOG_LINES: usize = 200;

struct Shared {
    /// Tree constants and the script's top-level variables, readable from any function or
    /// closure (resolved only for names that are not local variables).
    globals: RefCell<std::collections::HashMap<String, Dynamic>>,
    buffer: RefCell<Vec<Color>>,
    leds: Vec<Led>,
    leds_array: Array,
    rng: RefCell<fastrand::Rng>,
    log: RefCell<Vec<String>>,
    time: Cell<f64>,
    dt: Cell<f64>,
    frame: Cell<i64>,
    ops: Cell<u64>,
    budget: Cell<u64>,
}

impl Shared {
    fn log_line(&self, line: String) {
        let mut log = self.log.borrow_mut();
        if log.len() >= MAX_LOG_LINES {
            log.remove(0);
        }
        log.push(line);
    }

    fn begin(&self, budget: u64) {
        self.ops.set(0);
        self.budget.set(budget);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Hooks {
    /// Arity of `pixel` (1 or 2).
    pixel: Option<usize>,
    /// Arity of `frame` (0, 1 or 2).
    frame: Option<usize>,
    setup: bool,
}

/// Summary of the tree passed to scripts.
#[derive(Clone, Debug)]
pub struct TreeInfo {
    pub leds: Vec<Led>,
    pub height: f64,
    pub radius: f64,
}

impl TreeInfo {
    pub fn new(positions: &[[f32; 3]]) -> Self {
        let n = positions.len();
        let zmin = positions.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
        let zmax = positions.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
        let zmin = if zmin.is_finite() { zmin as f64 } else { 0.0 };
        let height = if zmax.is_finite() { (zmax as f64 - zmin).max(1e-6) } else { 1.0 };
        let mut radius: f64 = 0.0;
        let leds: Vec<Led> = positions
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
                let r = (x * x + y * y).sqrt();
                radius = radius.max(r);
                Led {
                    i: i as INT,
                    x,
                    y,
                    z,
                    h: ((z - zmin) / height).clamp(0.0, 1.0),
                    r,
                    a: (y.atan2(x) / std::f64::consts::TAU).rem_euclid(1.0),
                    f: if n > 1 { i as f64 / (n - 1) as f64 } else { 0.0 },
                }
            })
            .collect();
        Self {
            leds,
            height: zmax.max(0.0) as f64,
            radius: radius.max(1e-6),
        }
    }
}

/// A compiled pattern bound to one tree layout.
pub struct PatternEngine {
    engine: Engine,
    ast: AST,
    shared: Rc<Shared>,
    state: Dynamic,
    scope: Scope<'static>,
    hooks: Hooks,
    frame_budget: u64,
    needs_reset: bool,
    last_t: f64,
}

impl PatternEngine {
    /// Compile `code` for a tree. Runs the top-level statements once.
    pub fn compile(code: &str, positions: &[[f32; 3]], fps: f32) -> Result<Self, ScriptError> {
        let info = TreeInfo::new(positions);
        let leds_array: Array = info.leds.iter().map(|l| Dynamic::from(*l)).collect();
        let shared = Rc::new(Shared {
            globals: RefCell::new(tree_constants(&info, fps)),
            buffer: RefCell::new(vec![Color::BLACK; info.leds.len()]),
            leds: info.leds.clone(),
            leds_array,
            rng: RefCell::new(fastrand::Rng::with_seed(0x5EED)),
            log: RefCell::new(Vec::new()),
            time: Cell::new(0.0),
            dt: Cell::new(0.0),
            frame: Cell::new(0),
            ops: Cell::new(0),
            budget: Cell::new(SETUP_BUDGET),
        });

        let engine = new_engine(&shared);

        let ast = engine.compile(code).map_err(|e| {
            let pos = e.position();
            ScriptError {
                message: e.err_type().to_string(),
                line: pos.line(),
                column: pos.position(),
            }
        })?;
        // Looping over the LEDs inside Rhai is much cheaper than one call from Rust per LED.
        let prelude = engine
            .compile(PRELUDE)
            .map_err(|e| ScriptError::plain(format!("internal prelude: {e}")))?;
        let ast = ast.merge(&prelude);

        let mut hooks = Hooks::default();
        for f in ast.iter_functions() {
            match (f.name, f.params.len()) {
                ("pixel", n @ 1..=2) => hooks.pixel = Some(hooks.pixel.map_or(n, |m: usize| m.max(n))),
                ("frame", n @ 0..=2) => hooks.frame = Some(hooks.frame.map_or(n, |m: usize| m.max(n))),
                ("setup", 0) => hooks.setup = true,
                _ => {}
            }
        }
        if hooks.pixel.is_none() && hooks.frame.is_none() {
            return Err(ScriptError::plain(
                "A pattern must define `fn pixel(led, t)` (returns a colour for each LED) \
                 and/or `fn frame(t, dt)` (sets LEDs with set(i, colour)).",
            ));
        }

        // Run top-level statements, then expose their variables to functions as constants.
        let mut scope = Scope::new();
        shared.begin(SETUP_BUDGET);
        engine
            .run_ast_with_scope(&mut scope, &ast)
            .map_err(|e| eval_error(&e, SETUP_BUDGET))?;
        {
            let mut globals = shared.globals.borrow_mut();
            for (name, _constant, value) in scope.iter() {
                // Share big values so that reading them inside pixel() does not copy them.
                let value = if value.is_array() || value.is_map() { value.into_shared() } else { value };
                globals.insert(name.to_string(), value);
            }
        }
        scope.clear();

        Ok(Self {
            engine,
            ast,
            shared,
            state: Dynamic::from_map(rhai::Map::new()),
            scope,
            hooks,
            frame_budget: DEFAULT_FRAME_BUDGET,
            needs_reset: true,
            last_t: 0.0,
        })
    }

    pub fn led_count(&self) -> usize {
        self.shared.leds.len()
    }

    pub fn set_frame_budget(&mut self, ops: u64) {
        self.frame_budget = ops.max(10_000);
    }

    /// True when the pattern keeps state between frames (`frame()` or `setup()` hooks), so
    /// seeking requires replaying from the start.
    pub fn is_stateful(&self) -> bool {
        self.hooks.frame.is_some() || self.hooks.setup
    }

    /// Restart: black buffer, fresh state, reseeded random numbers, then `setup()`.
    pub fn reset(&mut self) -> Result<(), ScriptError> {
        self.needs_reset = false;
        self.last_t = 0.0;
        self.shared.buffer.borrow_mut().iter_mut().for_each(|c| *c = Color::BLACK);
        *self.shared.rng.borrow_mut() = fastrand::Rng::with_seed(0x5EED);
        self.shared.time.set(0.0);
        self.shared.dt.set(0.0);
        self.shared.frame.set(0);
        self.state = Dynamic::from_map(rhai::Map::new());
        if self.hooks.setup {
            self.shared.begin(SETUP_BUDGET);
            let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut self.state);
            let _ = self
                .engine
                .call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, "setup", ())
                .map_err(|e| eval_error(&e, SETUP_BUDGET))?;
        }
        Ok(())
    }

    /// Render the frame at time `t` (seconds since start); `dt` is the time since the last frame.
    pub fn step(&mut self, t: f64, dt: f64) -> Result<(), ScriptError> {
        if self.needs_reset || t + 1e-9 < self.last_t {
            self.reset()?;
        }
        self.last_t = t;
        let sh = &self.shared;
        sh.time.set(t);
        sh.dt.set(dt);
        sh.begin(self.frame_budget);
        let budget = self.frame_budget;

        if let Some(arity) = self.hooks.frame {
            let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut self.state);
            let res = match arity {
                0 => self.engine.call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, "frame", ()),
                1 => self.engine.call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, "frame", (t,)),
                _ => self.engine.call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, "frame", (t, dt)),
            };
            let _ = res.map_err(|e| eval_error(&e, budget))?;
        }

        if let Some(arity) = self.hooks.pixel {
            let n = sh.leds.len() as INT;
            let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut self.state);
            let res = if arity == 1 {
                self.engine.call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, "__xmas_pixels1", (n,))
            } else {
                self.engine.call_fn_with_options::<Dynamic>(opts, &mut self.scope, &self.ast, "__xmas_pixels2", (n, t))
            };
            let _ = res.map_err(|e| eval_error(&e, budget))?;
        }
        sh.frame.set(sh.frame.get() + 1);
        Ok(())
    }

    pub fn colors(&self) -> Vec<Rgb> {
        self.shared.buffer.borrow().iter().map(|c| c.to_rgb()).collect()
    }

    /// Lines written with `print()`/`debug()` since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.shared.log.borrow_mut())
    }

    /// Operations used by the last call to [`Self::step`].
    pub fn last_ops(&self) -> u64 {
        self.shared.ops.get()
    }
}

/// Render a pattern at the given times (seconds, ascending), stepping through every frame at
/// `fps` so stateful patterns behave as they do when playing.
pub fn render_frames(code: &str, positions: &[[f32; 3]], fps: f32, times: &[f64]) -> Result<Vec<Vec<Rgb>>, ScriptError> {
    let mut engine = PatternEngine::compile(code, positions, fps)?;
    let dt = 1.0 / fps.max(1.0) as f64;
    let last = times.iter().cloned().fold(0.0, f64::max);
    let mut out = Vec::with_capacity(times.len());
    let mut ti = 0;
    for f in 0..=((last / dt).round() as usize) {
        let t = f as f64 * dt;
        engine.step(t, if f == 0 { 0.0 } else { dt })?;
        while ti < times.len() && times[ti] <= t + 0.5 * dt {
            out.push(engine.colors());
            ti += 1;
        }
    }
    Ok(out)
}

fn eval_error(err: &EvalAltResult, budget: u64) -> ScriptError {
    let mut inner = err;
    let mut in_fn: Option<String> = None;
    while let EvalAltResult::ErrorInFunctionCall(name, _, e, _) = inner {
        if !name.starts_with("__xmas") {
            in_fn = Some(name.clone());
        }
        inner = e;
    }
    let pos: Position = inner.position();
    let mut message = match inner {
        EvalAltResult::ErrorTerminated(..) | EvalAltResult::ErrorTooManyOperations(..) => format!(
            "The pattern used more than {budget} operations in one frame. Look for an infinite loop or do less work per frame."
        ),
        _ => strip_position(&inner.to_string()),
    };
    if let Some(f) = in_fn {
        message = format!("{message} (in fn {f})");
    }
    if message.contains("Variable not found") {
        message.push_str(
            ". Functions only see their parameters, `this`, and top-level let/const values. \
             Keep changing state on `this` (e.g. this.count = 0 in setup()).",
        );
    } else if message.contains("Cannot modify") || message.contains("constant") {
        message.push_str(". Top-level variables are read-only inside functions; store changing values on `this`.");
    } else if message.contains("Function not found") && message.contains("i64") {
        message.push_str(". Hint: integers and floats are different types in Rhai; write 1.0 instead of 1 or use x.to_float().");
    }
    ScriptError {
        message,
        line: pos.line(),
        column: pos.position(),
    }
}

fn strip_position(s: &str) -> String {
    match s.rfind(" (line ") {
        Some(i) if s.ends_with(')') => s[..i].to_string(),
        _ => s.to_string(),
    }
}

type RResult<T> = Result<T, Box<EvalAltResult>>;

fn num(d: &Dynamic) -> RResult<f64> {
    if let Ok(f) = d.as_float() {
        return Ok(f);
    }
    if let Ok(i) = d.as_int() {
        return Ok(i as f64);
    }
    if let Ok(b) = d.as_bool() {
        return Ok(if b { 1.0 } else { 0.0 });
    }
    Err(format!("expected a number but got {}", d.type_name()).into())
}

/// Convert a script value into a colour. `Ok(None)` means "leave the LED unchanged".
fn to_color(d: &Dynamic) -> Result<Option<Color>, String> {
    if d.is_unit() {
        return Ok(None);
    }
    if let Some(c) = d.read_lock::<Color>() {
        return Ok(Some(*c));
    }
    if let Some(a) = d.read_lock::<Array>() {
        if a.len() >= 3 {
            let mut ch = [0f32; 3];
            for (k, v) in a.iter().take(3).enumerate() {
                ch[k] = num(v).map_err(|_| "an array that is not [r, g, b]".to_string())? as f32;
            }
            return Ok(Some(Color::new(ch[0], ch[1], ch[2])));
        }
        return Err(format!("an array of length {}", a.len()));
    }
    if let Some(s) = d.read_lock::<ImmutableString>() {
        return Rgb::parse(s.as_str())
            .map(|c| Some(Color::from(c)))
            .ok_or_else(|| format!("the string \"{}\" which is not a colour", s.as_str()));
    }
    if let Ok(i) = d.as_int() {
        return Ok(Some(Color::from(Rgb::from_u32(i as u32))));
    }
    if let Ok(f) = d.as_float() {
        let v = (f as f32).clamp(0.0, 1.0) * 255.0;
        return Ok(Some(Color::new(v, v, v)));
    }
    Err(format!("a value of type {}", d.type_name()))
}

fn color_arg(d: &Dynamic) -> RResult<Color> {
    match to_color(d) {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Ok(Color::BLACK),
        Err(m) => Err(format!("expected a colour but got {m}").into()),
    }
}

fn tree_constants(info: &TreeInfo, fps: f32) -> std::collections::HashMap<String, Dynamic> {
    let mut m = std::collections::HashMap::new();
    m.insert("N".into(), Dynamic::from(info.leds.len() as INT));
    m.insert("HEIGHT".into(), Dynamic::from(info.height));
    m.insert("RADIUS".into(), Dynamic::from(info.radius));
    m.insert("FPS".into(), Dynamic::from(fps as FLOAT));
    m.insert("PI".into(), Dynamic::from(std::f64::consts::PI));
    m.insert("TAU".into(), Dynamic::from(std::f64::consts::TAU));
    for (name, c) in [
        ("BLACK", Rgb::new(0, 0, 0)),
        ("WHITE", Rgb::new(255, 255, 255)),
        ("WARM_WHITE", Rgb::new(255, 180, 107)),
        ("RED", Rgb::new(255, 0, 0)),
        ("GREEN", Rgb::new(0, 255, 0)),
        ("BLUE", Rgb::new(0, 0, 255)),
        ("YELLOW", Rgb::new(255, 255, 0)),
        ("CYAN", Rgb::new(0, 255, 255)),
        ("MAGENTA", Rgb::new(255, 0, 255)),
        ("ORANGE", Rgb::new(255, 120, 0)),
        ("PURPLE", Rgb::new(140, 0, 255)),
        ("PINK", Rgb::new(255, 90, 160)),
        ("GOLD", Rgb::new(255, 190, 40)),
    ] {
        m.insert(name.into(), Dynamic::from(Color::from(c)));
    }
    m
}

fn new_engine(shared: &Rc<Shared>) -> Engine {
    let mut engine = Engine::new();
    engine.set_optimization_level(OptimizationLevel::Simple);
    engine.set_max_call_levels(48);
    engine.set_max_expr_depths(96, 48);
    engine.set_max_string_size(200_000);
    engine.set_max_array_size(200_000);
    engine.set_max_map_size(20_000);
    engine.set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
    engine.disable_symbol("eval");

    {
        let sh = shared.clone();
        // `on_var` is flagged as "volatile" (not actually deprecated) by Rhai.
        #[allow(deprecated)]
        engine.on_var(move |name, index, _ctx| {
            // index > 0 means the parser resolved a local variable; never shadow those.
            if index > 0 {
                return Ok(None);
            }
            Ok(sh.globals.borrow().get(name).cloned())
        });
    }
    {
        let sh = shared.clone();
        // Called once per operation, including inside nested calls such as closures run by
        // `filter`, whose own counters restart from zero; so count calls, not the argument.
        engine.on_progress(move |_count| {
            let used = sh.ops.get() + 1;
            sh.ops.set(used);
            if used > sh.budget.get() {
                Some(Dynamic::from("budget"))
            } else {
                None
            }
        });
    }
    {
        let sh = shared.clone();
        engine.on_print(move |s| sh.log_line(s.to_string()));
        let sh = shared.clone();
        engine.on_debug(move |s, _src, pos| {
            let line = match pos.line() {
                Some(l) => format!("[line {l}] {s}"),
                None => s.to_string(),
            };
            sh.log_line(line)
        });
    }

    register_types(&mut engine);
    register_math(&mut engine);
    register_frame_api(&mut engine, shared);
    engine
}

fn register_types(engine: &mut Engine) {
    engine
        .register_type_with_name::<Led>("Led")
        .register_get("i", |l: &mut Led| l.i)
        .register_get("x", |l: &mut Led| l.x)
        .register_get("y", |l: &mut Led| l.y)
        .register_get("z", |l: &mut Led| l.z)
        .register_get("h", |l: &mut Led| l.h)
        .register_get("r", |l: &mut Led| l.r)
        .register_get("a", |l: &mut Led| l.a)
        .register_get("f", |l: &mut Led| l.f)
        .register_fn("dist", |l: &mut Led, x: Dynamic, y: Dynamic, z: Dynamic| -> RResult<FLOAT> {
            let (dx, dy, dz) = (l.x - num(&x)?, l.y - num(&y)?, l.z - num(&z)?);
            Ok((dx * dx + dy * dy + dz * dz).sqrt())
        })
        .register_fn("to_string", |l: &mut Led| format!("Led#{} ({:.3}, {:.3}, {:.3})", l.i, l.x, l.y, l.z))
        .register_fn("to_debug", |l: &mut Led| format!("Led#{} ({:.3}, {:.3}, {:.3})", l.i, l.x, l.y, l.z));

    engine
        .register_type_with_name::<Color>("Color")
        .register_get("r", |c: &mut Color| c.r as FLOAT)
        .register_get("g", |c: &mut Color| c.g as FLOAT)
        .register_get("b", |c: &mut Color| c.b as FLOAT)
        .register_set("r", |c: &mut Color, v: FLOAT| c.r = v as f32)
        .register_set("g", |c: &mut Color, v: FLOAT| c.g = v as f32)
        .register_set("b", |c: &mut Color, v: FLOAT| c.b = v as f32)
        .register_set("r", |c: &mut Color, v: INT| c.r = v as f32)
        .register_set("g", |c: &mut Color, v: INT| c.g = v as f32)
        .register_set("b", |c: &mut Color, v: INT| c.b = v as f32)
        .register_fn("to_string", |c: &mut Color| {
            let k = c.to_rgb();
            format!("rgb({}, {}, {})", k.r, k.g, k.b)
        })
        .register_fn("to_debug", |c: &mut Color| {
            let k = c.to_rgb();
            format!("rgb({}, {}, {})", k.r, k.g, k.b)
        })
        .register_fn("to_hex", |c: &mut Color| format!("#{}", c.to_rgb().to_hex()))
        .register_fn("scale", |c: &mut Color, f: Dynamic| -> RResult<Color> { Ok(c.scale(num(&f)? as f32)) })
        .register_fn("brightness", |c: &mut Color| c.to_rgb().luma() as FLOAT)
        .register_fn("+", |a: Color, b: Color| a.add(b))
        .register_fn("-", |a: Color, b: Color| a.sub(b))
        .register_fn("*", |a: Color, b: Color| a.mul(b))
        .register_fn("*", |a: Color, f: FLOAT| a.scale(f as f32))
        .register_fn("*", |a: Color, f: INT| a.scale(f as f32))
        .register_fn("*", |f: FLOAT, a: Color| a.scale(f as f32))
        .register_fn("*", |f: INT, a: Color| a.scale(f as f32))
        .register_fn("/", |a: Color, f: FLOAT| a.scale(1.0 / f as f32))
        .register_fn("/", |a: Color, f: INT| a.scale(1.0 / f as f32))
        .register_fn("==", |a: Color, b: Color| a.to_rgb() == b.to_rgb())
        .register_fn("!=", |a: Color, b: Color| a.to_rgb() != b.to_rgb());

    // Constructors.
    engine
        .register_fn("rgb", |r: Dynamic, g: Dynamic, b: Dynamic| -> RResult<Color> {
            Ok(Color::new(num(&r)? as f32, num(&g)? as f32, num(&b)? as f32))
        })
        .register_fn("hsv", |h: Dynamic, s: Dynamic, v: Dynamic| -> RResult<Color> {
            Ok(Color::hsv(num(&h)? as f32, num(&s)? as f32, num(&v)? as f32))
        })
        .register_fn("hsv", |h: Dynamic| -> RResult<Color> { Ok(Color::hsv(num(&h)? as f32, 1.0, 1.0)) })
        .register_fn("color", |s: &str| -> RResult<Color> {
            Rgb::parse(s)
                .map(Color::from)
                .ok_or_else(|| format!("'{s}' is not a colour (use \"#rrggbb\" or a name like \"red\")").into())
        })
        .register_fn("hex", |s: &str| -> RResult<Color> {
            Rgb::parse(s)
                .map(Color::from)
                .ok_or_else(|| format!("'{s}' is not a hex colour like \"#ff8800\"").into())
        })
        .register_fn("heat", |t: Dynamic| -> RResult<Color> { Ok(Color::heat(num(&t)? as f32)) })
        .register_fn("mix", |a: Color, b: Color, t: Dynamic| -> RResult<Color> {
            Ok(a.mix(b, num(&t)? as f32))
        })
        .register_fn("lerp", |a: Color, b: Color, t: Dynamic| -> RResult<Color> {
            Ok(a.mix(b, num(&t)? as f32))
        })
        .register_fn("max", |a: Color, b: Color| a.max(b))
        .register_fn("palette", |t: Dynamic, colors: Array| -> RResult<Color> {
            sample_colors(num(&t)?, &colors, true)
        })
        .register_fn("gradient", |t: Dynamic, colors: Array| -> RResult<Color> {
            sample_colors(num(&t)?, &colors, false)
        });
}

fn sample_colors(t: f64, colors: &Array, wrap: bool) -> RResult<Color> {
    if colors.is_empty() {
        return Ok(Color::BLACK);
    }
    let cols: Vec<Color> = colors.iter().map(color_arg).collect::<RResult<_>>()?;
    if cols.len() == 1 {
        return Ok(cols[0]);
    }
    if wrap {
        let n = cols.len() as f64;
        let x = t.rem_euclid(1.0) * n;
        let i = x.floor() as usize % cols.len();
        let j = (i + 1) % cols.len();
        Ok(cols[i].mix(cols[j], (x - x.floor()) as f32))
    } else {
        let x = t.clamp(0.0, 1.0) * (cols.len() - 1) as f64;
        let i = (x.floor() as usize).min(cols.len() - 2);
        Ok(cols[i].mix(cols[i + 1], (x - i as f64) as f32))
    }
}

fn register_math(engine: &mut Engine) {
    // Integer overloads so that e.g. sqrt(2) works like sqrt(2.0).
    engine
        .register_fn("sin", |x: INT| (x as FLOAT).sin())
        .register_fn("cos", |x: INT| (x as FLOAT).cos())
        .register_fn("tan", |x: INT| (x as FLOAT).tan())
        .register_fn("sqrt", |x: INT| (x as FLOAT).sqrt())
        .register_fn("exp", |x: INT| (x as FLOAT).exp())
        .register_fn("ln", |x: INT| (x as FLOAT).ln())
        .register_fn("floor", |x: INT| x as FLOAT)
        .register_fn("ceiling", |x: INT| x as FLOAT)
        .register_fn("round", |x: INT| x as FLOAT);

    engine
        .register_fn("clamp", |x: Dynamic, lo: Dynamic, hi: Dynamic| -> RResult<FLOAT> {
            let (x, lo, hi) = (num(&x)?, num(&lo)?, num(&hi)?);
            Ok(x.max(lo).min(hi))
        })
        .register_fn("mix", |a: Dynamic, b: Dynamic, t: Dynamic| -> RResult<FLOAT> {
            let (a, b, t) = (num(&a)?, num(&b)?, num(&t)?);
            Ok(a + (b - a) * t)
        })
        .register_fn("lerp", |a: Dynamic, b: Dynamic, t: Dynamic| -> RResult<FLOAT> {
            let (a, b, t) = (num(&a)?, num(&b)?, num(&t)?);
            Ok(a + (b - a) * t)
        })
        .register_fn("smoothstep", |e0: Dynamic, e1: Dynamic, x: Dynamic| -> RResult<FLOAT> {
            let (e0, e1, x) = (num(&e0)?, num(&e1)?, num(&x)?);
            let t = if (e1 - e0).abs() < 1e-12 { if x < e0 { 0.0 } else { 1.0 } } else { ((x - e0) / (e1 - e0)).clamp(0.0, 1.0) };
            Ok(t * t * (3.0 - 2.0 * t))
        })
        .register_fn("step", |edge: Dynamic, x: Dynamic| -> RResult<FLOAT> {
            Ok(if num(&x)? < num(&edge)? { 0.0 } else { 1.0 })
        })
        .register_fn("fract", |x: Dynamic| -> RResult<FLOAT> { Ok(num(&x)?.rem_euclid(1.0)) })
        .register_fn("wave", |x: Dynamic| -> RResult<FLOAT> {
            Ok(0.5 + 0.5 * (num(&x)? * std::f64::consts::TAU).sin())
        })
        .register_fn("triangle", |x: Dynamic| -> RResult<FLOAT> {
            Ok(1.0 - (2.0 * num(&x)?.rem_euclid(1.0) - 1.0).abs())
        })
        .register_fn("pulse", |x: Dynamic, width: Dynamic| -> RResult<FLOAT> {
            Ok(if num(&x)?.rem_euclid(1.0) < num(&width)? { 1.0 } else { 0.0 })
        })
        .register_fn("map", |v: Dynamic, a: Dynamic, b: Dynamic, c: Dynamic, d: Dynamic| -> RResult<FLOAT> {
            let (v, a, b, c, d) = (num(&v)?, num(&a)?, num(&b)?, num(&c)?, num(&d)?);
            if (b - a).abs() < 1e-12 {
                return Ok(c);
            }
            Ok(c + (v - a) * (d - c) / (b - a))
        })
        .register_fn("atan2", |y: Dynamic, x: Dynamic| -> RResult<FLOAT> { Ok(num(&y)?.atan2(num(&x)?)) })
        .register_fn("hypot", |a: Dynamic, b: Dynamic| -> RResult<FLOAT> { Ok(num(&a)?.hypot(num(&b)?)) })
        .register_fn(
            "dist",
            |x1: Dynamic, y1: Dynamic, z1: Dynamic, x2: Dynamic, y2: Dynamic, z2: Dynamic| -> RResult<FLOAT> {
                let d = [num(&x1)? - num(&x2)?, num(&y1)? - num(&y2)?, num(&z1)? - num(&z2)?];
                Ok((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt())
            },
        )
        .register_fn("min", |a: Dynamic, b: Dynamic| -> RResult<FLOAT> { Ok(num(&a)?.min(num(&b)?)) })
        .register_fn("max", |a: Dynamic, b: Dynamic| -> RResult<FLOAT> { Ok(num(&a)?.max(num(&b)?)) })
        .register_fn("noise", |x: Dynamic| -> RResult<FLOAT> { Ok(noise::simplex3(num(&x)?, 0.0, 0.0)) })
        .register_fn("noise", |x: Dynamic, y: Dynamic| -> RResult<FLOAT> {
            Ok(noise::simplex3(num(&x)?, num(&y)?, 0.0))
        })
        .register_fn("noise", |x: Dynamic, y: Dynamic, z: Dynamic| -> RResult<FLOAT> {
            Ok(noise::simplex3(num(&x)?, num(&y)?, num(&z)?))
        })
        .register_fn("fbm", |x: Dynamic, y: Dynamic, z: Dynamic| -> RResult<FLOAT> {
            Ok(noise::fbm3(num(&x)?, num(&y)?, num(&z)?, 4))
        })
        .register_fn("fbm", |x: Dynamic, y: Dynamic, z: Dynamic, o: INT| -> RResult<FLOAT> {
            Ok(noise::fbm3(num(&x)?, num(&y)?, num(&z)?, o.clamp(1, 8) as u32))
        });
}

fn register_frame_api(engine: &mut Engine, shared: &Rc<Shared>) {
    let n = shared.leds.len();

    let sh = shared.clone();
    engine.register_fn("set", move |i: INT, c: Color| {
        if i >= 0 && (i as usize) < n {
            sh.buffer.borrow_mut()[i as usize] = c;
        }
    });
    let sh = shared.clone();
    engine.register_fn("set", move |i: INT, c: Dynamic| -> RResult<()> {
        let c = color_arg(&c)?;
        if i >= 0 && (i as usize) < n {
            sh.buffer.borrow_mut()[i as usize] = c;
        }
        Ok(())
    });
    let sh = shared.clone();
    engine.register_fn("add", move |i: INT, c: Dynamic| -> RResult<()> {
        let c = color_arg(&c)?;
        if i >= 0 && (i as usize) < n {
            let mut b = sh.buffer.borrow_mut();
            b[i as usize] = b[i as usize].add(c);
        }
        Ok(())
    });
    let sh = shared.clone();
    engine.register_fn("get", move |i: INT| -> Color {
        if i >= 0 && (i as usize) < n {
            sh.buffer.borrow()[i as usize]
        } else {
            Color::BLACK
        }
    });
    let sh = shared.clone();
    engine.register_fn("fill", move |c: Dynamic| -> RResult<()> {
        let c = color_arg(&c)?;
        sh.buffer.borrow_mut().iter_mut().for_each(|x| *x = c);
        Ok(())
    });
    let sh = shared.clone();
    engine.register_fn("clear", move || {
        sh.buffer.borrow_mut().iter_mut().for_each(|x| *x = Color::BLACK);
    });
    let sh = shared.clone();
    engine.register_fn("fade", move |f: Dynamic| -> RResult<()> {
        let f = num(&f)? as f32;
        sh.buffer.borrow_mut().iter_mut().for_each(|x| *x = x.scale(f));
        Ok(())
    });

    let sh = shared.clone();
    engine.register_fn("__put", move |i: INT, v: Dynamic| -> RResult<()> {
        match to_color(&v) {
            Ok(Some(c)) => {
                if i >= 0 && (i as usize) < n {
                    sh.buffer.borrow_mut()[i as usize] = c;
                }
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(msg) => Err(format!(
                "pixel() for LED {i} returned {msg}. Return a colour such as rgb(255, 0, 0) or hsv(0.5, 1, 1)"
            )
            .into()),
        }
    });

    // Spatial brushes: native loops over all LEDs, so particle effects stay fast.
    let sh = shared.clone();
    engine.register_fn(
        "glow",
        move |x: Dynamic, y: Dynamic, z: Dynamic, r: Dynamic, c: Dynamic| -> RResult<()> {
            let (x, y, z, r, c) = (num(&x)?, num(&y)?, num(&z)?, num(&r)?.max(1e-6), color_arg(&c)?);
            let mut buf = sh.buffer.borrow_mut();
            for (k, l) in sh.leds.iter().enumerate() {
                let d2 = (l.x - x).powi(2) + (l.y - y).powi(2) + (l.z - z).powi(2);
                if d2 < r * r {
                    let k1 = 1.0 - d2.sqrt() / r;
                    buf[k] = buf[k].add(c.scale((k1 * k1) as f32));
                }
            }
            Ok(())
        },
    );
    let sh = shared.clone();
    engine.register_fn(
        "ring",
        move |x: Dynamic, y: Dynamic, z: Dynamic, radius: Dynamic, width: Dynamic, c: Dynamic| -> RResult<()> {
            let (x, y, z) = (num(&x)?, num(&y)?, num(&z)?);
            let (radius, width, c) = (num(&radius)?, num(&width)?.max(1e-6), color_arg(&c)?);
            let mut buf = sh.buffer.borrow_mut();
            for (k, l) in sh.leds.iter().enumerate() {
                let d = ((l.x - x).powi(2) + (l.y - y).powi(2) + (l.z - z).powi(2)).sqrt();
                let k1 = 1.0 - (d - radius).abs() / width;
                if k1 > 0.0 {
                    buf[k] = buf[k].add(c.scale(k1 as f32));
                }
            }
            Ok(())
        },
    );
    let sh = shared.clone();
    engine.register_fn("near", move |x: Dynamic, y: Dynamic, z: Dynamic, r: Dynamic| -> RResult<Array> {
        let (x, y, z, r) = (num(&x)?, num(&y)?, num(&z)?, num(&r)?);
        let mut out = Array::new();
        for l in &sh.leds {
            let d = ((l.x - x).powi(2) + (l.y - y).powi(2) + (l.z - z).powi(2)).sqrt();
            if d < r {
                out.push(Dynamic::from_array(vec![Dynamic::from(l.i), Dynamic::from(d)]));
            }
        }
        Ok(out)
    });

    let sh = shared.clone();
    engine.register_fn("led", move |i: INT| -> RResult<Led> {
        if i >= 0 && (i as usize) < n {
            Ok(sh.leds[i as usize])
        } else {
            Err(format!("led({i}): index out of range (there are {n} LEDs, 0..{})", n.saturating_sub(1)).into())
        }
    });
    let sh = shared.clone();
    engine.register_fn("leds", move || -> Array { sh.leds_array.clone() });

    let sh = shared.clone();
    engine.register_fn("time", move || -> FLOAT { sh.time.get() });
    let sh = shared.clone();
    engine.register_fn("frame_number", move || -> INT { sh.frame.get() });

    // Random numbers (deterministic: reseeded on every restart).
    let sh = shared.clone();
    engine.register_fn("random", move || -> FLOAT { sh.rng.borrow_mut().f64() });
    let sh = shared.clone();
    engine.register_fn("random", move |a: Dynamic, b: Dynamic| -> RResult<FLOAT> {
        let (a, b) = (num(&a)?, num(&b)?);
        Ok(a + (b - a) * sh.rng.borrow_mut().f64())
    });
    let sh = shared.clone();
    engine.register_fn("random_int", move |a: INT, b: INT| -> INT {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        sh.rng.borrow_mut().i64(lo..=hi)
    });
    let sh = shared.clone();
    engine.register_fn("chance", move |p: Dynamic| -> RResult<bool> { Ok(sh.rng.borrow_mut().f64() < num(&p)?) });
    let sh = shared.clone();
    engine.register_fn("pick", move |a: Array| -> Dynamic {
        if a.is_empty() {
            Dynamic::UNIT
        } else {
            let i = sh.rng.borrow_mut().usize(0..a.len());
            a[i].clone()
        }
    });
    let sh = shared.clone();
    engine.register_fn("seed", move |s: INT| {
        *sh.rng.borrow_mut() = fastrand::Rng::with_seed(s as u64);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Project;

    fn tree() -> Vec<[f32; 3]> {
        Project::matt_parker_2021().leds
    }

    fn run(code: &str, t: f64) -> Result<Vec<Rgb>, ScriptError> {
        let mut e = PatternEngine::compile(code, &tree(), 30.0)?;
        e.step(t, 1.0 / 30.0)?;
        Ok(e.colors())
    }

    #[test]
    fn pixel_hook() {
        let c = run("fn pixel(led, t) { if led.i % 2 == 0 { RED } else { rgb(0, 0, 255) } }", 0.0).unwrap();
        assert_eq!(c[0], Rgb::new(255, 0, 0));
        assert_eq!(c[1], Rgb::new(0, 0, 255));
    }

    #[test]
    fn return_forms() {
        let c = run(
            r##"fn pixel(led) { switch led.i { 0 => [1, 2, 3], 1 => "#102030", 2 => 0xff0000, 3 => 0.5, _ => () } }"##,
            0.0,
        )
        .unwrap();
        assert_eq!(&c[..5], &[Rgb::new(1, 2, 3), Rgb::new(16, 32, 48), Rgb::new(255, 0, 0), Rgb::new(128, 128, 128), Rgb::BLACK]);
    }

    #[test]
    fn globals_visible_in_functions() {
        let code = "let speed = 2.0; const BASE = rgb(0, 10, 0); fn pixel(led, t) { BASE * speed }";
        assert_eq!(run(code, 0.0).unwrap()[7], Rgb::new(0, 20, 0));
        let code = "fn pixel(led, t) { if N == 500 && HEIGHT > 3.0 && RADIUS > 1.0 { WHITE } else { BLACK } }";
        assert_eq!(run(code, 0.0).unwrap()[0], Rgb::WHITE);
        // Closures can read top-level values too, and locals still shadow globals.
        let code = "let limit = 3; let table = [RED, BLUE];
            fn pixel(led, t) { let N = 2; let a = [1, 2, 3, 4, 5];
              if a.filter(|x| x > limit).len() == 2 && N == 2 { table[1] } else { BLACK } }";
        assert_eq!(run(code, 0.0).unwrap()[9], Rgb::new(0, 0, 255));
    }

    #[test]
    fn stateful_frame_and_setup() {
        let code = r#"
            fn setup() { this.count = 0; }
            fn frame(t, dt) {
                this.count += 1;
                fill(BLACK);
                set(this.count, WHITE);
            }
        "#;
        let mut e = PatternEngine::compile(code, &tree(), 30.0).unwrap();
        for k in 0..3 {
            e.step(k as f64 / 30.0, 1.0 / 30.0).unwrap();
        }
        let c = e.colors();
        assert_eq!(c[3], Rgb::WHITE);
        assert_eq!(c.iter().filter(|c| !c.is_black()).count(), 1);
        // Seeking backwards restarts the pattern.
        e.step(0.0, 0.0).unwrap();
        assert_eq!(e.colors()[1], Rgb::WHITE);
    }

    #[test]
    fn this_state_readable_in_pixel() {
        let code = r#"
            fn setup() { this.phase = []; for i in 0..N { this.phase.push(i % 3) } }
            fn pixel(led, t) { if this.phase[led.i] == 0 { GREEN } else { BLACK } }
        "#;
        let c = run(code, 0.0).unwrap();
        assert_eq!(c[0], Rgb::new(0, 255, 0));
        assert_eq!(c[1], Rgb::BLACK);
        assert_eq!(c[3], Rgb::new(0, 255, 0));
    }

    #[test]
    fn helpers() {
        let code = r#"
            fn pixel(led, t) {
                let a = clamp(5, 0, 1) + mix(0, 10, 0.5) + smoothstep(0, 1, 0.5) + fract(2.25) + wave(0.25);
                // 1 + 5 + 0.5 + 0.25 + 1 = 7.75
                let n = noise(led.x, led.y, led.z + t);
                let p = palette(0.5, [RED, BLUE]);
                if (a - 7.75).abs() < 1e-9 && n >= -1.0 && n <= 1.0 && p == rgb(255, 0, 0).mix(BLUE, 1.0) { p } else { BLACK }
            }
        "#;
        // palette(0.5, [RED, BLUE]) with wrapping: x = 0.5*2 = 1 -> colour index 1 = BLUE
        assert_eq!(run(code, 0.0).unwrap()[0], Rgb::new(0, 0, 255));
    }

    #[test]
    fn spatial_brushes() {
        let tree = tree();
        let p = tree[250];
        let code = format!(
            "fn frame(t) {{ clear(); glow({}, {}, {}, 0.3, WHITE); let hits = near({}, {}, {}, 0.3); \
             if hits.len() < 1 {{ throw \"no hits\"; }} ring(0.0, 0.0, 1.5, 0.5, 0.1, RED); }}",
            p[0], p[1], p[2], p[0], p[1], p[2]
        );
        let mut e = PatternEngine::compile(&code, &tree, 30.0).unwrap();
        e.step(0.0, 0.0).unwrap();
        let c = e.colors();
        assert_eq!(c[250].g, 255, "{:?}", c[250]);
        assert!(c.iter().any(|c| c.r > 0 && c.g == 0));
    }

    #[test]
    fn deterministic_random() {
        let code = "fn pixel(led, t) { hsv(random(), 1, 1) }";
        assert_eq!(run(code, 0.0).unwrap(), run(code, 0.0).unwrap());
    }

    #[test]
    fn errors_have_positions() {
        let e = PatternEngine::compile("fn pixel(led, t) {\n  let x = ;\n}", &tree(), 30.0).err().unwrap();
        assert_eq!(e.line, Some(2));
        let e = run("fn pixel(led, t) {\n  undefined_fn(1)\n}", 0.0).unwrap_err();
        assert_eq!(e.line, Some(2));
        assert!(e.message.contains("undefined_fn"), "{}", e.message);
        let e = run("fn pixel(led, t) { missing_var }", 0.0).unwrap_err();
        assert!(e.message.contains("this"), "{}", e.message);
        assert!(PatternEngine::compile("let x = 1;", &tree(), 30.0).is_err());
    }

    #[test]
    fn budget_stops_infinite_loops() {
        let mut e = PatternEngine::compile("fn frame(t) { loop { } }", &tree(), 30.0).unwrap();
        e.set_frame_budget(200_000);
        let err = e.step(0.0, 0.0).unwrap_err();
        assert!(err.message.contains("operations"), "{}", err.message);
    }

    #[test]
    fn print_goes_to_log() {
        let mut e = PatternEngine::compile("fn frame(t) { print(`t=${t}`); }", &tree(), 30.0).unwrap();
        e.step(1.5, 0.0).unwrap();
        assert_eq!(e.take_log(), vec!["t=1.5".to_string()]);
    }

    #[test]
    fn no_imports_or_eval() {
        assert!(run(r#"import "foo" as f; fn pixel(led, t) { RED }"#, 0.0).is_err());
        assert!(PatternEngine::compile(r#"fn pixel(led, t) { eval("1") }"#, &tree(), 30.0).is_err());
    }

    #[test]
    fn performance_smoke() {
        // Not a strict benchmark; guards against accidental pathological slowness.
        let code = "fn pixel(led, t) { hsv(led.h * 0.5 + t * 0.2 + led.a, 1.0, 0.5 + 0.5 * wave(led.z - t)) }";
        let mut e = PatternEngine::compile(code, &tree(), 30.0).unwrap();
        let start = std::time::Instant::now();
        for f in 0..30 {
            e.step(f as f64 / 30.0, 1.0 / 30.0).unwrap();
        }
        let per_frame = start.elapsed().as_secs_f64() / 30.0;
        eprintln!("pixel pattern: {:.2} ms/frame for 500 LEDs, {} ops", per_frame * 1000.0, e.last_ops());
        assert!(per_frame < 0.25);
    }
}
