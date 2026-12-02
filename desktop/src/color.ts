import type { Device } from "./types";

export function kelvinToChannels(kelvin: number): [number, number, number] {
  const temp = kelvin / 100;
  let red: number;
  let green: number;
  let blue: number;
  if (temp <= 66) {
    red = 255;
    green = 99.4708025861 * Math.log(temp) - 161.1195681661;
    blue = temp <= 19 ? 0 : 138.5177312231 * Math.log(temp - 10) - 305.0447927307;
  } else {
    red = 329.698727446 * (temp - 60) ** -0.1332047592;
    green = 288.1221695283 * (temp - 60) ** -0.0755148492;
    blue = 255;
  }
  const clamp = (value: number) => Math.max(0, Math.min(255, Math.round(value)));
  return [clamp(red), clamp(green), clamp(blue)];
}

export function hsvToChannels(hue: number, sat: number, value: number): [number, number, number] {
  const h = ((hue % 360) + 360) % 360;
  const s = Math.max(0, Math.min(100, sat)) / 100;
  const v = Math.max(0, Math.min(100, value)) / 100;
  const c = v * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = v - c;
  let red = 0;
  let green = 0;
  let blue = 0;
  if (h < 60) [red, green, blue] = [c, x, 0];
  else if (h < 120) [red, green, blue] = [x, c, 0];
  else if (h < 180) [red, green, blue] = [0, c, x];
  else if (h < 240) [red, green, blue] = [0, x, c];
  else if (h < 300) [red, green, blue] = [x, 0, c];
  else [red, green, blue] = [c, 0, x];
  const channel = (n: number) => Math.round((n + m) * 255);
  return [channel(red), channel(green), channel(blue)];
}

export function packRgb(red: number, green: number, blue: number): number {
  return ((red & 255) << 16) | ((green & 255) << 8) | (blue & 255);
}

export function unpackRgb(rgb: number): [number, number, number] {
  return [(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255];
}

export function channelsCss(channels: [number, number, number], brightness = 1): string {
  const factor = Math.max(0.16, Math.min(1, brightness));
  const [red, green, blue] = channels.map((channel) => Math.round(channel * factor));
  return `rgb(${red}, ${green}, ${blue})`;
}

export function deviceChannels(device: Device): [number, number, number] {
  if (device.colorMode === 2) return kelvinToChannels(device.ct || 4000);
  return unpackRgb(device.rgb);
}

export function deviceColor(device: Device, followBrightness = true): string {
  if (device.family === "network" || device.family === "printer") return "#9a9084";
  if (device.family === "bravia" || device.family === "androidtv") {
    return device.power === "on" ? "#e2a15a" : "#6e655c";
  }
  const brightness = device.power === "on" ? (followBrightness ? device.bright / 100 : 1) : 0.2;
  return channelsCss(deviceChannels(device), brightness);
}

export function rgbToHsv(rgb: number): { hue: number; sat: number } {
  const [red, green, blue] = unpackRgb(rgb).map((channel) => channel / 255);
  const max = Math.max(red, green, blue);
  const min = Math.min(red, green, blue);
  const delta = max - min;
  let hue = 0;
  if (delta !== 0) {
    if (max === red) hue = 60 * (((green - blue) / delta) % 6);
    else if (max === green) hue = 60 * ((blue - red) / delta + 2);
    else hue = 60 * ((red - green) / delta + 4);
  }
  if (hue < 0) hue += 360;
  const sat = max === 0 ? 0 : (delta / max) * 100;
  return { hue: Math.round(hue) % 360, sat: Math.round(sat) };
}

export function activeHueSat(device: Device): { hue: number; sat: number } {
  if (device.colorMode === 3) return { hue: device.hue, sat: device.sat };
  return rgbToHsv(device.rgb);
}
