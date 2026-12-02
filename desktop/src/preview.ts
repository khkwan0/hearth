import { activeHueSat, hsvToChannels, kelvinToChannels, packRgb } from "./color";
import type { Device } from "./types";

const support = [
  "set_power",
  "toggle",
  "set_bright",
  "set_rgb",
  "set_hsv",
  "set_ct_abx",
  "set_name",
];

function device(partial: Partial<Device> & Pick<Device, "id" | "ip" | "name" | "model">): Device {
  return {
    port: 55443,
    family: "yeelight",
    kind: "light",
    fwVer: "45",
    support,
    power: "on",
    bright: 70,
    colorMode: 1,
    ct: 4000,
    rgb: 0xff7a3c,
    hue: 24,
    sat: 80,
    connected: true,
    link: "connected",
    lastSeenMs: Date.now(),
    portsChecked: true,
    services: [],
    ...partial,
  };
}

export function previewDevices(): Device[] {
  return [
    device({
      id: "0x000000000015243f",
      ip: "192.168.1.42",
      name: "Desk",
      model: "color4",
      bright: 72,
      rgb: 0xff7a3c,
      hue: 24,
      sat: 77,
    }),
    device({
      id: "0x0000000000152440",
      ip: "192.168.1.43",
      name: "Shelf",
      model: "strip6",
      power: "on",
      bright: 40,
      colorMode: 3,
      rgb: 0x6a7cff,
      hue: 230,
      sat: 70,
    }),
    device({
      id: "0x0000000000152441",
      ip: "192.168.1.44",
      name: "Hall",
      model: "mono1",
      power: "off",
      bright: 30,
      colorMode: 2,
      ct: 2700,
      support: ["set_power", "toggle", "set_bright", "set_ct_abx", "set_name"],
      sat: 0,
    }),
    device({
      id: "0x0000000000152442",
      ip: "192.168.1.45",
      name: "Ceiling",
      model: "ceiling4",
      power: "off",
      bright: 100,
      colorMode: 2,
      ct: 4500,
      connected: false,
      link: "offline",
      lastSeenMs: Date.now() - 120_000,
    }),
    device({
      id: "bravia:192.168.1.20",
      ip: "192.168.1.20",
      name: "Living room",
      model: "BRAVIA 2015",
      family: "bravia",
      kind: "tv",
      port: 80,
      support: ["pair"],
      power: "off",
      bright: 0,
      sat: 0,
      colorMode: 0,
      services: ["80/tcp Web", "8008/tcp Cast"],
    }),
    device({
      id: "atv:192.168.1.29",
      ip: "192.168.1.29",
      name: "SHIELD",
      model: "SHIELD Android TV",
      family: "androidtv",
      kind: "tv",
      port: 6466,
      support: ["set_power", "key", "volume_up", "volume_down", "mute"],
      power: "on",
      bright: 30,
      sat: 0,
      colorMode: 0,
      services: ["8008/tcp Cast", "6466/tcp Android remote"],
    }),
    device({
      id: "net:192.168.1.31",
      ip: "192.168.1.31",
      name: "Ken's phone",
      model: "iPhone",
      family: "network",
      kind: "phone",
      port: 0,
      support: ["presence"],
      power: "",
      bright: 0,
      sat: 0,
      colorMode: 0,
      services: ["62078/tcp Phone sync"],
    }),
    device({
      id: "ipp:192.168.1.18",
      ip: "192.168.1.18",
      name: "Office printer",
      model: "MFC-L3750CDW",
      family: "printer",
      kind: "printer",
      port: 631,
      fwVer: "Idle · toner low warning · BK 20%",
      support: ["status"],
      power: "on",
      bright: 0,
      sat: 0,
      colorMode: 0,
      services: ["631/tcp Printing", "9100/tcp Printing", "161/udp SNMP"],
    }),
    device({
      id: "kasa:demo",
      ip: "192.168.1.50",
      name: "Kettle",
      model: "HS100",
      family: "kasa",
      kind: "plug",
      power: "on",
      port: 9999,
      support: ["set_power", "toggle", "set_name"],
      bright: 100,
      sat: 0,
      colorMode: 0,
    }),
  ];
}

export function applyLocal(devices: Device[], id: string, method: string, params: unknown[]): Device[] {
  return devices.map((device) => {
    if (device.id !== id) return device;
    const next = { ...device, link: "connected", connected: true, lastSeenMs: Date.now() };
    const value = params[0];
    if (method === "set_power" && typeof value === "string") next.power = value;
    if (method === "toggle") next.power = next.power === "on" ? "off" : "on";
    if (method === "set_bright" && typeof value === "number") next.bright = value;
    if (method === "set_ct_abx" && typeof value === "number") {
      next.ct = value;
      next.colorMode = 2;
    }
    if (method === "set_rgb" && typeof value === "number") {
      next.rgb = value;
      next.colorMode = 1;
      const hs = activeHueSat(next);
      next.hue = hs.hue;
      next.sat = hs.sat;
    }
    if (method === "set_hsv" && typeof value === "number" && typeof params[1] === "number") {
      next.hue = value;
      next.sat = params[1];
      next.colorMode = 3;
      const [red, green, blue] = hsvToChannels(next.hue, next.sat, next.bright);
      next.rgb = packRgb(red, green, blue);
    }
    if (method === "set_name" && typeof value === "string") next.name = value;
    if (next.colorMode === 2) {
      const [red, green, blue] = kelvinToChannels(next.ct);
      next.rgb = packRgb(red, green, blue);
    }
    return next;
  });
}
