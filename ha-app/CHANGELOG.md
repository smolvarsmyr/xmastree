# Changelog

## 0.1.2

- When a pattern is chosen before the tree was sent, the status sensor and log now say that the
  app has no WLED controllers yet and to send the tree from the web app.
- Web app: "Send tree and patterns" is now one button, "Check connection" warns when the app
  has no tree, and sending a single pattern sends the tree along.

## 0.1.1

- Fix "s6-overlay-suexec: fatal: can only run as pid 1" when Home Assistant builds the app on
  its own base image: the app now starts the xmastree program directly.

## 0.1.0

- First release: plays xmastree patterns on WLED at full speed, shows up in Home Assistant as
  the "Xmas tree" light (patterns as effects) with a status sensor, takes the tree and patterns
  from the web app, and serves MCP for AI assistants.
