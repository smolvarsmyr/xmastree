# Changelog

## 0.1.1

- Fix "s6-overlay-suexec: fatal: can only run as pid 1" when Home Assistant builds the app on
  its own base image: the app now starts the xmastree program directly.

## 0.1.0

- First release: plays xmastree patterns on WLED at full speed, shows up in Home Assistant as
  the "Xmas tree" light (patterns as effects) with a status sensor, takes the tree and patterns
  from the web app, and serves MCP for AI assistants.
