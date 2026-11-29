# Writing light patterns

Patterns are small scripts in [Rhai](https://rhai.rs/book/), a simple language that looks like
JavaScript/Rust. A pattern computes the colour of every LED from its 3D position and the time.

## The two hooks

```rhai
// Called for every LED on every frame. Return its colour.
fn pixel(led, t) {
    hsv(led.h - t * 0.2, 1.0, 1.0)      // rainbow bands moving up
}
```

```rhai
// Called once per frame, before pixel(). Set LEDs yourself. Good for particles.
fn frame(t, dt) {
    fade(0.9);                           // dim everything (leaves trails)
    set(random_int(0, N - 1), WHITE);    // light a random LED
}
```

Define `pixel`, `frame`, or both (then `frame` runs first and `pixel` overrides LEDs it
returns a colour for; return `()` from `pixel` to keep what `frame` set). Optional
`fn setup()` runs once at the start and whenever the pattern restarts.

`t` is the time in seconds since the start, `dt` the time since the previous frame.
`pixel(led)` and `frame()`/`frame(t)` are also accepted.

## State: `this`

Inside `setup`, `frame` and `pixel`, `this` is an object map that persists between frames.

```rhai
fn setup() { this.phase = []; for i in 0..N { this.phase.push(random()) } }
fn pixel(led, t) { WARM_WHITE * wave(this.phase[led.i] + t * 0.5) }
```

Top-level `let`/`const` values are visible everywhere (functions and closures) but are
**read-only** inside functions. Keep anything that changes on `this`.

## LEDs

| property | meaning |
|---|---|
| `led.i` | index along the string, `0..N-1` (integer) |
| `led.x`, `led.y`, `led.z` | position. `z` is up and starts at 0 at the lowest light; the trunk is `x = y = 0`; `x`/`y` are about `-1..1` |
| `led.h` | height as a fraction of the tree, `0` (bottom) to `1` (top) |
| `led.r` | distance from the trunk (0 at the trunk, about 1 at the widest point) |
| `led.a` | angle around the trunk in turns, `0..1` (`0` = +x, `0.25` = +y) |
| `led.f` | index as a fraction along the string, `0..1` |
| `led.dist(x, y, z)` | distance to a point |

`led(i)` returns LED `i`; `leds()` returns an array of all LEDs (call it once, not per pixel).

Constants: `N` (number of LEDs), `HEIGHT` (top z), `RADIUS` (widest distance from the trunk),
`FPS`, `PI`, `TAU`.

## Colours

Colour channels are 0–255 floats and do not clip until output, so `c * 0.5` and `a + b` work.

| function | |
|---|---|
| `rgb(r, g, b)` | 0–255 each |
| `hsv(h, s, v)` | hue in turns (`0..1`, wraps: 0 red, 1/3 green, 2/3 blue), saturation and value `0..1`. `hsv(h)` = full saturation and brightness |
| `color("gold")`, `hex("#ff8800")` | names: red, green, blue, white, warm white, orange, gold, pink, purple, … |
| `heat(t)` | fire colours: black → red → orange → yellow → white for `t` in `0..1` |
| `mix(a, b, t)` | blend two colours (also works on numbers) |
| `palette(t, [c1, c2, …])` | cycle smoothly through colours (`t` wraps at 1) |
| `gradient(t, [c1, c2, …])` | like `palette` but clamped at the ends |
| `c.r`, `c.g`, `c.b` | read or write channels |
| `c * 0.5`, `a + b`, `a - b`, `a * b` | arithmetic; `c.scale(f)` |

Constants: `BLACK WHITE WARM_WHITE RED GREEN BLUE YELLOW CYAN MAGENTA ORANGE PURPLE PINK GOLD`.

`pixel` may also return `[r, g, b]`, `"#rrggbb"`, `0xRRGGBB`, a number `0..1` (white
brightness) or `()` (leave unchanged).

## Setting LEDs from `frame`

`set(i, c)`, `add(i, c)` (additive), `get(i)`, `fill(c)`, `clear()`, `fade(f)` (multiply all
LEDs by `f`). The colour buffer persists between frames. Out-of-range indices are ignored.

Spatial brushes work on every LED near a point in 3D and are fast (they run natively):

| function | |
|---|---|
| `glow(x, y, z, radius, c)` | add a soft ball of light, brightest at the centre |
| `ring(x, y, z, radius, width, c)` | add a spherical shell of the given radius and thickness (explosions, ripples) |
| `near(x, y, z, radius)` | array of `[index, distance]` pairs for the LEDs within `radius` |

For particles (snow, sparks, fireworks) keep a list on `this`, move it in `frame()` and draw
each particle with `glow`/`ring`. That is far faster than looping over all particles inside
`pixel()`.

## Maths and helpers

Built in: `sin cos tan asin acos atan sqrt exp ln log abs floor ceiling round min max sign`,
`x ** y` (power), `x.to_float()`, `x.to_int()`.

| function | |
|---|---|
| `clamp(x, lo, hi)`, `mix(a, b, t)`, `lerp(a, b, t)` | |
| `smoothstep(e0, e1, x)`, `step(edge, x)` | smooth 0→1 transition (`e0 > e1` inverts it) |
| `fract(x)` | fractional part (`0..1`, also for negatives) |
| `wave(x)` | `0.5 + 0.5·sin(2πx)`: a 0–1 wave with period 1 |
| `triangle(x)` | 0→1→0 over each period of 1 |
| `pulse(x, width)` | 1 for the first `width` of each period, else 0 |
| `map(v, a, b, c, d)` | map `v` from `a..b` to `c..d` |
| `atan2(y, x)`, `hypot(a, b)`, `dist(x1, y1, z1, x2, y2, z2)` | |
| `noise(x)`, `noise(x, y)`, `noise(x, y, z)` | smooth simplex noise, about `-1..1` |
| `fbm(x, y, z)`, `fbm(x, y, z, octaves)` | layered noise (more detail) |
| `random()`, `random(a, b)` | float in `0..1` / `a..b` |
| `random_int(a, b)` | integer from `a` to `b` inclusive |
| `chance(p)` | true with probability `p` |
| `pick(array)` | random element |
| `seed(n)` | reseed (random numbers restart identically every time the pattern restarts) |
| `time()`, `frame_number()` | current time and frame counter |
| `print(x)` | write to the pattern log (handy for debugging) |

## Rhai gotchas

* **Integer division truncates**: `led.i / N` is `0`. Use `led.f`, or `led.i.to_float() / N`.
* Integers and floats are different types: write `1.0`, not `1`, where a float is meant.
  Most helpers here accept both.
* Every statement ends with `;` except the last expression of a block, which is its value.
* `if` is an expression: `let c = if led.z > 1.0 { RED } else { BLUE };`
* Object maps: `#{ x: 1.0, y: 2.0 }`; arrays: `[1, 2, 3]`, `a.push(x)`, `a.len()`,
  `a.retain(|p| p.life > 0.0)`, `a.filter(|x| x > 1)`.
* Loops: `for i in 0..N { }`, `for p in this.particles { }`, `while cond { }`, `loop { break; }`.
* String interpolation: `` print(`t = ${t}`) ``.
* A frame may use at most a few million operations; avoid nested loops over all LEDs or all
  particles inside `pixel` (that is N² work) and use the spatial brushes instead.

## File header

Pattern files may start with metadata comments:

```rhai
// name: Candy cane
// description: Red and white stripes spiral around the tree.
// fps: 30
// duration: 10
```

## Examples

### Spinning plane (two colours split by a rotating, tilted plane)

```rhai
let above = rgb(0, 220, 255);
let below = rgb(255, 160, 0);
fn pixel(led, t) {
    let a = t * 2.0;
    let side = led.x * a.cos() + led.y * a.sin();
    if led.z - HEIGHT / 2.0 > side * 1.6 { above } else { below }
}
```

### Expanding ring from the middle

```rhai
fn pixel(led, t) {
    let d = led.dist(0.0, 0.0, HEIGHT * 0.5);
    let ring = 1.0 - clamp((d - fract(t * 0.4) * 2.5).abs() / 0.15, 0.0, 1.0);
    hsv(t * 0.1, 1.0, ring)
}
```

### Fireworks (particles with state)

```rhai
fn setup() { this.bursts = []; this.next = 0.0; }

fn frame(t, dt) {
    if t >= this.next {
        this.bursts.push(#{ x: random(-0.6, 0.6), y: random(-0.6, 0.6), z: random(0.6, HEIGHT - 0.4),
                            start: t, color: hsv(random(), 0.85, 1.0) });
        this.next = t + random(0.3, 1.0);
    }
    this.bursts.retain(|b| t - b.start < 2.2);
    clear();
    for b in this.bursts {
        let age = t - b.start;
        ring(b.x, b.y, b.z, age * 1.1, 0.18, b.color * (1.0 - age / 2.2));
    }
}
```

### Snow (particles drawn with glow)

```rhai
fn setup() {
    this.flakes = [];
    for k in 0..25 { this.flakes.push(#{ x: random(-1.0, 1.0), y: random(-1.0, 1.0), z: random(0.0, HEIGHT) }); }
}

fn frame(t, dt) {
    fill(rgb(0, 4, 30));
    for i in 0..this.flakes.len() {
        this.flakes[i].z -= 0.4 * dt;
        if this.flakes[i].z < 0.0 { this.flakes[i].z = HEIGHT; }
        let f = this.flakes[i];
        glow(f.x, f.y, f.z, 0.22, WHITE);
    }
}
```

### Fire from noise

```rhai
fn pixel(led, t) {
    let n = fbm(led.x * 1.4, led.y * 1.4, led.z * 1.1 - t * 1.6);
    let level = clamp(1.15 - led.h * 1.25 + n * 0.55, 0.0, 1.0);
    heat(level * level)
}
```

### Sparkles with trails (frame hook)

```rhai
fn frame(t, dt) {
    fade(0.85);
    for k in 0..4 { set(random_int(0, N - 1), pick([WHITE, GOLD, ICE])); }
}
let ICE = rgb(120, 200, 255);
```
