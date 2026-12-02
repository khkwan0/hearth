export type DeviceLink = "connected" | "discovered" | "offline";

export type Device = {
  id: string;
  ip: string;
  port: number;
  model: string;
  family: string;
  kind: string;
  fwVer: string;
  support: string[];
  power: string;
  bright: number;
  colorMode: number;
  ct: number;
  rgb: number;
  hue: number;
  sat: number;
  name: string;
  connected: boolean;
  link: DeviceLink | string;
  lastSeenMs: number;
  portsChecked: boolean;
  services: string[];
};

export type DiscoveryStatus = {
  listening: boolean;
  passive: boolean;
  port: number;
  lastScanMs: number;
  lastError: string | null;
  interfaces: string[];
};

export type Transition = {
  effect: "smooth" | "sudden";
  ms: number;
};

export type CommandError = {
  deviceId: string;
  message: string;
};
