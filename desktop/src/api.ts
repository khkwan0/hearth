import { invoke } from "@tauri-apps/api/core";
import type { CommandError, Device, DiscoveryStatus, Transition } from "./types";

export const inDesktopShell =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const timers = new Map<string, number>();
const lastAt = new Map<string, number>();
const pending = new Map<string, () => void>();

export function effectArgs(transition: Transition): [string, number] {
  return transition.effect === "sudden" ? ["sudden", 0] : ["smooth", transition.ms];
}

export function throttle(key: string, fn: () => void, ms = 280) {
  const now = Date.now();
  const elapsed = now - (lastAt.get(key) ?? 0);
  if (elapsed >= ms) {
    const existing = timers.get(key);
    if (existing) {
      window.clearTimeout(existing);
      timers.delete(key);
    }
    pending.delete(key);
    lastAt.set(key, now);
    fn();
    return;
  }
  pending.set(key, fn);
  if (!timers.has(key)) {
    const handle = window.setTimeout(() => {
      timers.delete(key);
      lastAt.set(key, Date.now());
      const next = pending.get(key);
      pending.delete(key);
      next?.();
    }, ms - elapsed);
    timers.set(key, handle);
  }
}

export function flushThrottle(key: string) {
  const existing = timers.get(key);
  if (existing) {
    window.clearTimeout(existing);
    timers.delete(key);
  }
  const next = pending.get(key);
  pending.delete(key);
  if (next) {
    lastAt.set(key, Date.now());
    next();
  }
}

function report(err: unknown) {
  const text = err instanceof Error ? err.message : String(err);
  window.dispatchEvent(new CustomEvent("hearth-error", { detail: text }));
}

export function command(id: string, method: string, params: unknown[]) {
  if (!inDesktopShell) {
    window.dispatchEvent(new CustomEvent("hearth-local", { detail: { id, method, params } }));
    return Promise.resolve();
  }
  return invoke("command", { id, method, params }).catch(report);
}

export function sendPower(id: string, on: boolean, transition: Transition) {
  return command(id, "set_power", [on ? "on" : "off", ...effectArgs(transition)]);
}

export function sendBright(id: string, bright: number, transition: Transition) {
  const value = Math.max(1, Math.min(100, Math.round(bright)));
  throttle(`bright:${id}`, () => {
    void command(id, "set_bright", [value, ...effectArgs(transition)]);
  });
}

export function sendCt(id: string, ct: number, transition: Transition) {
  const value = Math.max(1700, Math.min(6500, Math.round(ct)));
  throttle(`ct:${id}`, () => {
    void command(id, "set_ct_abx", [value, ...effectArgs(transition)]);
  });
}

export function sendHsv(id: string, hue: number, sat: number, transition: Transition) {
  const h = ((Math.round(hue) % 360) + 360) % 360;
  const s = Math.max(0, Math.min(100, Math.round(sat)));
  throttle(`hsv:${id}`, () => {
    void command(id, "set_hsv", [h, s, ...effectArgs(transition)]);
  });
}

export function sendRgb(id: string, rgb: number, transition: Transition) {
  throttle(`rgb:${id}`, () => {
    void command(id, "set_rgb", [rgb >>> 0, ...effectArgs(transition)]);
  });
}

export function sendPair(id: string) {
  return command(id, "pair", []);
}

export function sendCode(id: string, code: string) {
  return command(id, "pair", [code.trim()]);
}

export function sendKey(id: string, key: string) {
  return command(id, "key", [key]);
}

export function sendVolume(id: string, direction: "volume_up" | "volume_down" | "mute") {
  return command(id, direction, []);
}

export function sendName(id: string, name: string) {
  return command(id, "set_name", [name.slice(0, 64)]);
}

export function scanNow() {
  if (!inDesktopShell) {
    window.dispatchEvent(new CustomEvent("hearth-scan"));
    return Promise.resolve();
  }
  return invoke("scan_now").catch(report);
}

export function addDevice(ip: string, port: number | null) {
  if (!inDesktopShell) {
    const id = `ip:${ip}`;
    window.dispatchEvent(new CustomEvent("hearth-add", { detail: { id, ip, port: port ?? 55443 } }));
    return Promise.resolve(id);
  }
  return invoke<string>("add_device", { ip, port: port && port > 0 ? port : null });
}

export function loadDevices() {
  return invoke<Device[]>("devices_snapshot");
}

export function loadDiscovery() {
  return invoke<DiscoveryStatus>("discovery_status");
}

export type { CommandError };
