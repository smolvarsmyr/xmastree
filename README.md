# xmastree — scan, visualise and program 3D Christmas tree lights

A Rust app for addressable LED trees driven by [WLED](https://kno.wled.ge/). It runs on the
desktop (Linux, Windows, macOS), in the browser, and on Android phones (as an installable web
app).

* **Scan your tree in 3D** with a webcam or phone camera. The app lights the LEDs one at a time,
  finds each one in the camera image, and lets you click to correct or skip any LED before it moves
  on. Scans from several sides are combined into 3D coordinates, with automatic perspective
  correction and repair of outliers.
* **Drive one or many WLED controllers** (one per strip, on separate ESP32s) over Wi-Fi: DDP over UDP
  on the desktop, or WLED's JSON API / WebSocket in the browser.
* **Live-code light patterns** in a small scripting language and watch them in a 3D view, much like
  [sirxemic's xmastree-app](https://github.com/sirxemic/xmastree-app). Play them on the tree, export
  them as GIFT CSV, and load the CSV animations and coordinate files made for Matt Parker's tree
  (see [`examples/`](examples) and [`coords_2021.csv`](coords_2021.csv)).
* **Let an AI design patterns.** A built-in [MCP](https://modelcontextprotocol.io) server lets
  Claude (or any MCP client) read the tree layout, write patterns, look at rendered previews and play
  them on the tree. You see them appear live in the app.

| Live-coding patterns | Scanning with a camera |
|---|---|
| ![Patterns tab](docs/screenshots/patterns.png) | ![Scan tab](docs/screenshots/scan.png) |
| **3D result of a scan** | **On Android (Chrome)** |
| ![Solved positions](docs/screenshots/solved.png) | <img src="docs/screenshots/phone.png" alt="Phone layout" width="260"> |

## Getting started

**Open [smolvarsmyr.github.io/xmastree](https://smolvarsmyr.github.io/xmastree/)** in Chrome.
Nothing to install, and it works on a laptop and on a phone.

* **On a phone:** choose **⋮ → Install app** (or *Add to Home screen*). It then starts like an
  app and works without internet, and the back camera can scan the tree.
* **Connecting to WLED:** enter each controller by IP address (`192.168.1.50`) or `.local` name,
  and allow Chrome to *connect to devices on your local network* when it asks. That needs
  Chrome 142 or newer; other browsers block requests from a web page to local devices.
* Your tree, scans and saved patterns are stored in the browser on that device. Use **Tree →
  Save tree…** and **Open tree…** to move them to another device.

The browser can't stream to WLED as fast as the desktop app (no UDP) and can't run the AI
connector. For those, see [Desktop app and building from source](#desktop-app-and-building-from-source).

## Setting up the lights

1. Flash [WLED](https://kno.wled.ge/basics/getting-started/) on each ESP32 and set its LED count.
   Use a single segment covering the whole strip.
2. In the **Tree** tab add one controller per strip **in wiring order**. LEDs are numbered globally:
   the first controller's LEDs come first. **Test** reads the WLED version and LED count;
   **Blink** shows which strip is which.
3. Protocol:
   * **Auto**: DDP over UDP (port 4048) on the desktop, JSON API in the browser.
   * **DDP**: realtime streaming, the smoothest option. Desktop only.
   * **JSON API**: works everywhere, but slow for full animations.
   * **WebSocket DDP**: realtime streaming from the browser. Needs recent WLED firmware that accepts
     binary DDP on `/ws`, and a page served over `http://`.
4. Switch **💡 Lights** on in the top bar to send what you see to the tree. **Hand back to WLED**
   returns control to WLED's own effects.

No hardware yet? **Add simulated tree** creates a virtual tree. The **Simulated tree** camera
photographs it, so you can try the whole scan → solve → play flow.

## Scanning the tree

1. Put the camera on something steady, point it at the tree and dim the room.
2. In the **Scan** tab start the camera and press **Scan new view**. The app turns off all LEDs,
   takes a reference frame, then lights the LEDs one by one.
   * If it finds an LED with enough confidence it moves on by itself. Otherwise it waits for you:
     press **Enter** to accept, **click** the LED in the image to place it by hand, **S** to skip a
     hidden LED, **R** to retry or **B** to go back. Turn off *Advance automatically* to confirm
     every LED yourself.
3. Turn the tree **90° clockwise** (seen from above), or walk 90° counter-clockwise around it, and
   scan the next view. Four views (0°, 90°, 180°, 270°) find almost every LED.
4. Press **Compute 3D positions**. The solver
   * fits each view's scale and offset and every LED's position by least squares,
   * estimates how far away the camera was and corrects for perspective,
   * ignores inconsistent detections (reflections),
   * fills LEDs seen from one direction only, or not at all, from their neighbours along the string,
   * repairs LEDs that sit implausibly far from both neighbours.

   Check the result in 3D, select uncertain LEDs to light them or rescan them by hand, and press
   **Use these positions**. If the tree looks mirrored, you turned it the other way; press
   **Mirror**.

On the built-in simulator (camera noise, hidden LEDs, reflections and perspective), the full
pipeline has a median error of about 0.003 tree radii (under 2 mm on a tree 1 m wide), even with a
camera that lags 0.3 s behind the lights.

The tree is saved as YAML (`*.tree.yaml`): controllers, one `[x, y, z]` per LED, the LEDs whose
positions were estimated, and the raw 2D detections, so you can solve again later. Coordinates
use the GIFT convention: `z` is up from 0 at the lowest LED, the trunk is `x = y = 0`, and `x`/`y`
span −1..1. **Export GIFT CSV** writes the classic `x,y,z` file. Old coordinate CSVs (like
`coords_2021.csv`) can be opened directly.

## Writing patterns

Patterns are small [Rhai](https://rhai.rs) scripts. Return a colour for every LED:

```rust
// name: Rainbow rise
fn pixel(led, t) {
    hsv(led.h - t * 0.25, 1.0, 1.0)   // led.h = height 0..1, t = seconds
}
```

Or animate particles with state kept on `this`:

```rust
fn setup() { this.flakes = []; for k in 0..25 { this.flakes.push(#{ x: random(-1.0, 1.0), y: random(-1.0, 1.0), z: random(0.0, HEIGHT) }); } }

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

The full reference is in [`crates/core/docs/patterns.md`](crates/core/docs/patterns.md), also
available in the app (**📖 Guide**). It covers LED properties (`x y z h r a f`), colours, noise,
randomness, spatial brushes (`glow`, `ring`, `near`) and examples. Thirteen example patterns
are built in. **Save** stores your own in the library. **Export GIFT CSV** renders a pattern
into the `FRAME_ID,R_0,G_0,B_0,…` format. **Play a CSV animation** plays files like those in
[`examples/`](examples) (set the frame rate; GIFT files do not store it).

Scripts are sandboxed: no file or network access, and an operation budget per frame stops
runaway loops.

## Home Assistant

The **xmastree app for Home Assistant** plays your patterns on the tree at full speed, with no
computer switched on. The tree appears in Home Assistant as the **Xmas tree** light, with every
pattern in its effect list, so it works in dashboards, automations and with voice assistants.

1. In Home Assistant: **Settings → Apps → ⋮ → Repositories**, add
   `https://github.com/smolvarsmyr/xmastree`, then install and start **xmastree**. It needs the
   Mosquitto broker app and the MQTT integration.
2. In the web app: **🌲 Tree tab → Home Assistant app**, enter
   `http://homeassistant.local:8099`, then press **Send tree** and **Send my patterns**.
3. In Home Assistant, pick a pattern as the light's effect.

Full instructions are in [`ha-app/DOCS.md`](ha-app/DOCS.md). The app also serves MCP, so an AI
assistant can write patterns straight onto the tree.

No Home Assistant OS? [`docs/home-assistant.md`](docs/home-assistant.md) covers running the same
player on any computer, and two exports that need no app: **WLED presets** (a short looping
playlist stored on the controller) and a Home Assistant script (low frame rate).

## Let an AI program the lights (MCP)

The **💬 AI** tab shows the exact configuration for your machine. In short:

* **Claude Desktop**: add to `claude_desktop_config.json`:

  ```json
  { "mcpServers": { "xmastree": { "command": "/path/to/xmastree", "args": ["mcp"] } } }
  ```

* **Claude Code**: `claude mcp add xmastree -- /path/to/xmastree mcp`. Or connect to the
  running app over HTTP: `claude mcp add --transport http xmastree http://127.0.0.1:7878/mcp`.

`xmastree mcp` speaks MCP over stdio. While the desktop app is open, it forwards every request to
the app, so patterns appear in the 3D view and go to the lights. When the app is closed, it plays
patterns to the controllers in the saved tree file itself. On a Raspberry Pi next to the tree,
`xmastree-cli mcp` does the same without any GUI.

Tools: `get_tree_info`, `get_pattern_guide`, `preview_pattern` (returns rendered images of the
tree), `play_pattern`, `save_pattern`, `list_patterns`, `get_pattern`, `set_leds`,
`set_brightness`, `stop`, `get_status`, `export_csv`.

The HTTP endpoint only listens on `127.0.0.1` and rejects requests from web pages on other origins.

Then ask for something like *“Make a slow snowfall with a few golden stars twinkling near the top,
and play it on the tree.”*

## Command line

`xmastree <command>` (or the GUI-free `xmastree-cli <command>`):

```text
mcp [--tree FILE] [--standalone]      MCP server on stdio
serve [--data DIR] [--mqtt-host H]     always-on player with HTTP API and MQTT (the Home Assistant app)
play PATTERN|FILE.csv [--fps N]        play a library pattern, .rhai file or GIFT animation
preview PATTERN [--out FILE.png]       render pictures of a pattern
export PATTERN --out FILE.csv          render a pattern to a GIFT animation
ha-script PATTERN [--seconds S --fps N | --still-at S] [--once]
                                       write a Home Assistant script that plays a pattern
wled-presets PATTERN [--seconds S --fps N | --still-at S]
                                       save a pattern as WLED presets/playlist
convert INPUT OUTPUT                   tree YAML <-> GIFT coordinate CSV
info | patterns | wled HOST
```

The tree file and the pattern library live in `~/.local/share/xmastree/` (Linux),
`~/Library/Application Support/xmastree/` (macOS) or `%APPDATA%\xmastree\data\` (Windows).
Set `XMASTREE_HOME` to use another folder.

## Desktop app and building from source

The desktop app adds smooth DDP streaming over UDP, webcams and network (phone) cameras,
finding WLED controllers on the network, and the MCP server for AI assistants. Install
[Rust](https://rustup.rs), then:

```sh
cargo run --release -p xmastree
```

On Linux you need the usual GUI development packages (`libgtk-3-dev libxkbcommon-dev`) and
`libclang-dev` for the webcam bindings.

You can also keep the phone as just a camera for the desktop app: run an IP-camera app on it
and choose **Network camera** (a JPEG snapshot URL like `http://PHONE:8080/shot.jpg` or an
MJPEG stream).

To run the web version locally:

```sh
cargo install trunk
rustup target add wasm32-unknown-unknown
cd crates/app && trunk serve --release      # http://127.0.0.1:8080
```

The camera only works on a secure page: `https://…` or `http://localhost`. Every push to
`main` rebuilds the website through [`.github/workflows/pages.yml`](.github/workflows/pages.yml).

## Project layout

| crate | |
|---|---|
| [`crates/core`](crates/core) | Tree model and file formats, the Rhai pattern engine, GIFT animations, WLED protocols (DDP, JSON, WebSocket), LED detection, the scan state machine, the multi-view 3D solver, the simulator and the preview renderer. Platform independent; networking and the player behind the `native` feature. |
| [`crates/mcp`](crates/mcp) | MCP server (stdio and Streamable HTTP), the headless host, the always-on `serve` player (HTTP API + MQTT) and the command line interface. |
| [`crates/app`](crates/app) | The egui/eframe app for desktop and web: 3D viewer, editor, cameras (webcam, network camera, browser `getUserMedia`, simulator) and outputs. |
| [`crates/cli`](crates/cli) | `xmastree-cli`, the headless binary. |
| [`ha-app`](ha-app) | The Home Assistant app (`repository.yaml` at the root makes this repository an app repository). |

`cargo test --workspace` runs the tests. They include an end-to-end scan of a simulated tree from
four sides through the real detector, scanner and solver.

## Credits

* Matt Parker's tree, its coordinates and the GIFT format: *“My 500-LED xmas tree got into Harvard”*
  ([video](https://youtu.be/WuMRJf6B5Q4)) and the
  [GSD-6338](https://github.com/GSD6338) course material. Community animations in
  [`examples/`](examples) come from the contributors credited in this repository's history.
* The live-coding visualiser idea comes from [sirxemic/xmastree-app](https://github.com/sirxemic/xmastree-app).

---

## Original repository: xmastree2021

Code and coordinates for Matt's 2021 xmas tree.

This repository contains the code and coordinates used for Matt's 2021 Christmas tree, as featured
in ["My 500-LED xmas tree got into Harvard."](https://youtu.be/WuMRJf6B5Q4).

`coords_2021.csv` are the coordinates of Matt's 2021 tree in GIFT format.

⚠️ The first few entries are identical because they were scanned incorrectly and so were set to
the same value as the first 'correct' LED.

`light_fixer.py` is the original source code from the video. It corrects coordinates in 'pixel
space' but does not convert to GIFT.

Code in the `examples` folder has been provided by other contributors!

Most of what you need is probably over on the Harvard Graduate School of Design repository:
["GSD-6338: Introduction to Computational Design"](https://github.com/GSD6338)

### Further work

* ["MPTree - Matt Parker's Tree Emulator"](https://santiagodg.github.io/mptree/): load your local
  GIFT files and CSV light sequences directly in your browser.
* [Xmas Tree Lights Live Coding App](https://github.com/sirxemic/xmastree-app): code the xmas
  lights directly in the browser and see immediate results. Available online
  [here](https://sirxemic.github.io/xmastree-app/).
