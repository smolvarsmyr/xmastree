# Using xmastree patterns in Home Assistant

**Recommended: the xmastree app.** If you run Home Assistant OS (you have **Settings → Apps**),
install the xmastree app. It plays patterns at full speed with no computer on, and the tree
appears as the **Xmas tree** light with every pattern in its effect list. Setup:
[`ha-app/DOCS.md`](../ha-app/DOCS.md).

Without Home Assistant OS, the same player runs on any always-on computer on your network, such
as a Raspberry Pi, a NAS or a Docker host:

```sh
xmastree-cli serve --data ~/xmastree --mqtt-host 192.168.1.10 --mqtt-user USER --mqtt-password PASS
```

It shows up in Home Assistant through your MQTT broker exactly like the app, and the web app
sends it your tree and patterns at `http://<that computer>:8099`.

If you can't run the player at all, there are two exports from the web app (**☰ → 🏠 Export to
Home Assistant / WLED**) that need nothing extra running:

| | How it works | Good for |
|---|---|---|
| **A. Home Assistant script** | A script you paste into Home Assistant sends each frame to WLED over HTTP. | Still pictures; animations are slow (a few frames per second). |
| **B. WLED presets** | The frames are stored on the WLED controller as presets plus a looping playlist. | Short loops that run on the controller alone (up to 10 fps). |

WLED itself cannot run custom effect code, which is why these turn the pattern into frames.

## A. Home Assistant script

### One-time setup

Home Assistant scripts have no built-in "send HTTP request" action, so add one generic command
that every exported script uses. Add this to `configuration.yaml`, for example with the *File
editor* or *Studio Code Server* add-on, then restart Home Assistant (**Developer tools → YAML →
Restart**):

```yaml
rest_command:
  xmastree_wled:
    url: "http://{{ host }}/json/state"
    method: post
    content_type: "application/json"
    payload: "{{ payload }}"
    timeout: 5
```

If `configuration.yaml` already has a `rest_command:` section, add only the `xmastree_wled:`
part under it. The export window's **Copy configuration.yaml part** button copies this text.

### Export a pattern

1. Make sure your WLED controllers are set up in xmastree's 🌲 Tree tab. The script sends to
   their addresses, so use addresses Home Assistant can reach (an IP address is safest).
2. Open the pattern in the ✨ Patterns tab and choose **☰ → 🏠 Export to Home Assistant / WLED…**
3. Keep **Home Assistant script** selected. Choose **Animation** (length, frame rate, and
   whether it loops until stopped) or **Still picture** (a moment of the pattern).
4. Press **📋 Copy script** (or **Export script** to save a `.yaml` file).

On the command line: `xmastree ha-script "Candy cane" --seconds 6 --fps 4` (add `--once` to
play once instead of looping, or `--still-at 2` for a still picture).

### Add it to Home Assistant

1. **Settings → Automations & scenes → Scripts → + Create script → Create new script.**
2. Open the **⋮** menu (top right) → **Edit in YAML**.
3. Replace everything with the copied script and press **Save**.

The script is now `script.tree_candy_cane` (Home Assistant derives the id from the name).
Run it from a dashboard button or tile, or start it from an automation:

```yaml
alias: "Tree: candy cane at sunset"
triggers:
  - trigger: sun
    event: sunset
actions:
  - action: script.turn_on
    target:
      entity_id: script.tree_candy_cane
```

* **Stop it** with `script.turn_off` (or the stop button on the script). The LEDs keep the last
  frame.
* **Back to WLED's own effects:** pick an effect in WLED or Home Assistant's WLED integration,
  or make a small script with the action below. It unfreezes the strip and ends live mode.

  ```yaml
  - action: rest_command.xmastree_wled
    data:
      host: "192.168.1.50"
      payload: '{"live":false,"seg":{"frz":false}}'
  ```

* **Several controllers** are handled in one script: each frame is sent to all of them in
  parallel.
* The script switches the lights on first: WLED ignores per-LED colours sent in the same
  command that switches it on.
* Home Assistant sends each frame over the network, so 2–5 frames per second works best. A
  long, fast animation makes a big script; the export window shows its size.

## B. WLED presets

The frames are stored on the controller itself, so the pattern also runs when Home Assistant
is down, and you can select it like any other WLED preset.

1. In the export window choose **WLED presets**, an animation (up to 10 fps) or still picture,
   and a **first preset id** (an animation uses that id for its playlist and the next ids for
   the frames; WLED holds up to 250 presets).
2. Press **Read presets from the controllers**. WLED's restore replaces *all* presets, so this
   keeps your existing ones in the exported file. If ids clash, the window says which are free.
3. Press **Export presets.json**. You get one file per controller.
4. For each controller open `http://<controller IP>` → **Config (⚙) → Security & Updates →
   Backup & restore**. Press **Backup presets** (to be safe), then **Restore presets** with that
   controller's file.
5. In Home Assistant, the WLED integration (**Settings → Devices & services**) lists the
   pattern in the controller's **playlist** select (animations) or **preset** select (still
   pictures). If the controller was added before, choose **Reload** on the integration first.

Command line: `xmastree wled-presets "Candy cane" --seconds 6 --fps 5 --out-dir ~/wled-export`
(reads the existing presets from each controller unless you pass `--no-merge`).

The presets use segment 0, so keep one segment covering the whole strip (WLED's default).
WLED may gamma-correct the colours, so they can look slightly different than in xmastree.
