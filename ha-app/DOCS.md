# xmastree app for Home Assistant

This app plays your xmastree light patterns on the WLED controllers of your Christmas tree, at
full speed, with no computer switched on. In Home Assistant the tree appears as one light,
**Xmas tree**: turn it on and off, set the brightness, and choose a pattern from its effect
list. Use it in dashboards, automations and with voice assistants.

You design and scan the tree in the [xmastree web app](https://smolvarsmyr.github.io/xmastree/)
and send the tree and your patterns to this app.

## Install

1. **Settings → Apps → ⋮ (top right) → Repositories**, add
   `https://github.com/smolvarsmyr/xmastree` and close the dialog.
2. Find **xmastree** in the app list (refresh the page if needed) and press **Install**. The
   install only downloads a small program and takes about a minute.
3. The **Mosquitto broker** app must be installed and running, with the **MQTT** integration set
   up (Home Assistant offers it under **Settings → Devices & services** once Mosquitto runs).
   That is how the Xmas tree light appears.
4. **Start** the app. Its **Log** tab should say `listening on port 8099` and
   `Connected to MQTT broker`.

## Send your tree and patterns

In the web app:

1. **🌲 Tree tab → Home Assistant app**: set the address to `http://homeassistant.local:8099`
   (or `http://<Home Assistant IP>:8099`) and press **Check connection**.
2. Press **Send tree and patterns**. The app needs the tree (your WLED controllers and the
   scanned LED positions) before the Xmas tree light can show anything, so don't skip this.
   It also sends the patterns you saved; the 13 built-in examples are already in the app. Send
   it again whenever you change controllers, rescan or add patterns. In the ✨ Patterns tab,
   **☰ → Send to Home Assistant app** sends the pattern in the editor (and the tree with it).

New patterns appear in the light's effect list right away.

Chrome may ask to *look for and connect to any device on your local network*; allow it. If
`homeassistant.local` does not work, use Home Assistant's IP address. Enter your WLED
controllers by IP address in the web app too: `.local` names may not resolve inside the app.

## Use it in Home Assistant

The **Xmas tree** device (under **Settings → Devices & services → MQTT**) has:

* `light.xmas_tree`: on/off, brightness, and **effect** = pattern.
* `sensor.xmas_tree_status`: what is playing, or the error if a pattern failed.

Start a pattern at sunset:

```yaml
alias: "Tree: snow at sunset"
triggers:
  - trigger: sun
    event: sunset
actions:
  - action: light.turn_on
    target:
      entity_id: light.xmas_tree
    data:
      effect: Snowfall
      brightness_pct: 70
```

Turn it off at midnight with `light.turn_off`. Turning the light on without an effect resumes
the last pattern. After a restart or update of Home Assistant, the app resumes what was
playing.

## Configuration

* **Access token** (optional): when set, the web app and AI assistants must send this token to
  change anything. Enter the same token in the web app's Tree tab. Without a token, anyone on
  your home network can change the tree's patterns.
* **When the light is turned off**:
  * `release` (default) hands the LEDs back to WLED, which returns to its own effect, or stays
    off if it was off;
  * `blackout` keeps them dark.

## AI assistants

The app also serves MCP, so an AI assistant can write and play patterns directly on the tree.
For example, with Claude Code:

```sh
claude mcp add --transport http xmastree http://homeassistant.local:8099/mcp
# with an access token:
claude mcp add --transport http xmastree http://homeassistant.local:8099/mcp --header "Authorization: Bearer YOUR_TOKEN"
```

Then ask for something like *"Make a slow golden snowfall and play it on the tree."* Patterns
the assistant saves appear in the light's effect list.

## Troubleshooting

* **The light does not appear**: check that Mosquitto runs and the MQTT integration is set up,
  then restart the app. The log says whether it found the broker.
* **The tree does not light up**: check the app's log and the status sensor. If it says there
  are no WLED controllers, press **Send tree and patterns** in the web app. Make sure the tree
  was sent and its controllers use IP addresses Home Assistant can reach. While the app streams,
  WLED pauses its own effects.
* **Port 8099 in use**: another app uses the port; stop it or tell us in an issue.
