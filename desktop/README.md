# Hearth

Tauri app that finds lights and plugs on the LAN and controls the ones that speak a local protocol.

Yeelight discovery uses UDP `239.255.255.250:1982` with `ST: wifi_bulb`, then a TCP connection on the light's port, usually `55443`. The other families are found with SSDP, mDNS, or a UDP broadcast:

| Family | How it is found | Control |
| --- | --- | --- |
| Kasa | UDP port 9999 | The local XOR protocol |
| Shelly | mDNS `_shelly._tcp` | HTTP |
| Wemo | SSDP | SOAP |
| WLED | mDNS `_wled._tcp` | HTTP JSON |
| Tasmota | mDNS name | HTTP commands |
| WiZ | UDP port 38899 | JSON |
| Govee | UDP multicast scan | JSON, when LAN control is on |
| Hue | SSDP or mDNS | Bridge link button, then the local API |

```bash
npm install
npm run tauri dev
```

Packages, using the same deb and AppImage build as LINE for Linux:

```bash
npm run release
```

That writes a `.deb` and an `.AppImage` into `desktop/release/`. From the repository root, the same command runs this script.

On Linux, compilation needs `libwebkit2gtk-4.1-dev`, `libsoup-3.0-dev`, and `libjavascriptcoregtk-4.1-dev`.

The window's close button hides the app. A tray icon stays running: open the window from it, turn all devices on or off, or toggle one. Quit is in that menu.

Hue bridge logins are stored in the app config directory as `bridges.json`.
