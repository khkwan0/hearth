import type { Device } from "./types";

const MODEL_LABELS: Record<string, string> = {
  mono: "White bulb",
  mono1: "White bulb",
  mono6: "White bulb",
  color: "Color bulb",
  color1: "Color bulb",
  color4: "Color bulb",
  stripe: "Light strip",
  strip6: "Light strip",
  ceiling: "Ceiling light",
  ceiling1: "Ceiling light",
  ceiling4: "Ceiling light",
  desklamp: "Desk lamp",
  lamp: "Lamp",
  lamp1: "Lamp",
  bslamp: "Bedside lamp",
  bslamp1: "Bedside lamp",
};

const BRANDS: Record<string, string> = {
  yeelight: "Yeelight",
  kasa: "Kasa",
  shelly: "Shelly",
  wemo: "Wemo",
  wled: "WLED",
  tasmota: "Tasmota",
  govee: "Govee",
  wiz: "WiZ",
  hue: "Hue",
  "hue-bridge": "Hue bridge",
  bravia: "Sony",
  androidtv: "Android TV",
  printer: "Printer",
};

export function modelLabel(device: Pick<Device, "model" | "family" | "kind" | "name">): string {
  const family = device.family || "yeelight";
  if (family === "network") {
    const title = device.name.trim().toLowerCase();
    if (title && device.model && device.model.trim().toLowerCase() !== title) return device.model;
    return kindLabel(device.kind);
  }
  if (family === "yeelight") return yeelightModel(device.model);
  const brand = BRANDS[family] ?? "Device";
  if (!device.model || device.model.toLowerCase() === brand.toLowerCase()) return brand;
  return `${brand} ${device.model}`;
}

function kindLabel(kind: string): string {
  switch (kind) {
    case "tv":
      return "TV";
    case "phone":
      return "Phone";
    case "printer":
      return "Printer";
    case "speaker":
      return "Speaker";
    case "computer":
      return "Computer";
    case "router":
      return "Router";
    default:
      return "Host";
  }
}

function yeelightModel(model: string): string {
  const key = model.toLowerCase();
  if (MODEL_LABELS[key]) return MODEL_LABELS[key];
  if (key.includes("ceil")) return "Ceiling light";
  if (key.includes("strip") || key.includes("stripe")) return "Light strip";
  if (key.includes("lamp")) return "Lamp";
  if (key.includes("mono")) return "White bulb";
  if (key.includes("color")) return "Color bulb";
  return model || "Yeelight";
}

export function isNetwork(device: Pick<Device, "family" | "support">): boolean {
  return device.family === "network" || device.support.includes("presence");
}

export function isScreen(device: Pick<Device, "family">): boolean {
  return device.family === "bravia" || device.family === "androidtv";
}

export function isPrinter(device: Pick<Device, "family">): boolean {
  return device.family === "printer";
}

export function glyphKind(
  device: Pick<Device, "model" | "kind">,
): "strip" | "ceiling" | "bulb" | "plug" | "hub" | "tv" | "phone" | "printer" | "speaker" | "computer" | "router" | "device" {
  if (device.kind === "plug") return "plug";
  if (device.kind === "bridge") return "hub";
  if (device.kind === "tv") return "tv";
  if (device.kind === "phone") return "phone";
  if (device.kind === "printer") return "printer";
  if (device.kind === "speaker") return "speaker";
  if (device.kind === "computer") return "computer";
  if (device.kind === "router") return "router";
  if (device.kind === "device") return "device";
  const key = device.model.toLowerCase();
  if (key.includes("strip") || key.includes("stripe")) return "strip";
  if (key.includes("ceil")) return "ceiling";
  return "bulb";
}

export function displayName(device: Pick<Device, "name" | "ip" | "kind" | "model" | "family">): string {
  const name = device.name.trim();
  if (name) return name;
  if (device.family === "network" && device.model.trim()) return device.model.trim();
  const tail = device.ip.split(".").pop();
  const noun =
    device.kind === "plug"
      ? "Plug"
      : device.kind === "bridge"
        ? "Bridge"
        : device.kind === "tv"
          ? "TV"
          : device.kind === "phone"
            ? "Phone"
            : device.kind === "printer"
              ? "Printer"
              : device.kind === "speaker"
                ? "Speaker"
                : device.kind === "computer"
                  ? "Computer"
                  : device.kind === "router"
                    ? "Router"
                    : device.kind === "device"
                      ? "Device"
                      : "Light";
  return tail ? `${noun} ${tail}` : noun;
}

const LIGHT_METHODS = new Set([
  "set_power",
  "toggle",
  "set_bright",
  "set_rgb",
  "set_hsv",
  "set_ct_abx",
  "set_name",
]);

export function supports(device: Device, method: string): boolean {
  if (!device.support || device.support.length === 0) return LIGHT_METHODS.has(method);
  return device.support.includes(method);
}

export function supportsColor(device: Device): boolean {
  return supports(device, "set_hsv") || supports(device, "set_rgb");
}

export function supportsTemperature(device: Device): boolean {
  return supports(device, "set_ct_abx");
}

export function isOn(device: Device): boolean {
  return device.power === "on";
}

export function serviceLabel(service: string): string {
  const [port, ...rest] = service.split(" ");
  const name = rest.join(" ");
  return name ? `${name} · ${port}` : service;
}

export function seenLabel(lastSeenMs: number, now: number): string {
  const seconds = Math.max(0, Math.round((now - lastSeenMs) / 1000));
  if (seconds < 2) return "just now";
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  return `${Math.floor(minutes / 60)}h ago`;
}
