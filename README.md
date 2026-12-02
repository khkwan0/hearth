# Hearth

Desktop controller for lights and plugs on the local network. The app lives in `desktop/`.

Hearth listens for devices that announce themselves and searches again every few seconds. You can also add a device by IP if multicast is blocked.

Yeelight bulbs still need LAN Control turned on in the Yeelight phone app. A Hue bridge needs its link button, then Pair in Hearth. The computer has to be on the same network as the devices.

## Run

Install the WebKitGTK development libraries once:

```bash
sudo apt install libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev build-essential
```

Then:

```bash
cd desktop
npm install
npm run tauri dev
```

`npm run release` from the repository root (or from `desktop/`) writes a `.deb` and an `.AppImage` into `desktop/release/`.

## What it controls

Anything below that answers on the LAN, without a cloud account:

- Yeelight bulbs, strips, and ceiling lights
- Philips Hue lights, after the bridge is paired
- TP-Link Kasa plugs, dimmers, and bulbs
- Shelly relays and lights
- Wemo switches
- WLED controllers
- Tasmota plugs and lights
- WiZ bulbs
- Govee lights that have LAN control enabled

Power is common to all of them. Brightness, color, and white temperature show up only when the device reports them. Shift-click or Ctrl-click selects more than one. Space toggles the current selection, or every reachable device from the overview.

Closing the window leaves the app in the system tray. The tray menu opens the window again, turns every device on or off, and toggles each one. Quit from that menu exits.

## Deprecated: mobile app

The React Native app at the repository root (`App.js`, `src/`, `ios/`, `android/`) is deprecated. It only controlled Yeelight bulbs and is not maintained. Use the desktop app.
