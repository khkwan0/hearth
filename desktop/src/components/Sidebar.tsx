import { useEffect, useMemo, useRef, useState } from "react";
import type { Device, DiscoveryStatus } from "../types";
import { deviceColor } from "../color";
import { displayName, isNetwork, modelLabel } from "../devices";
import { LightGlyph } from "../glyphs";

type Props = {
  devices: Device[];
  selected: string[];
  discovery: DiscoveryStatus | null;
  now: number;
  onSelectionChange: (ids: string[]) => void;
  onScan: () => void;
  onAdd: (ip: string, port: number | null) => Promise<void>;
};

export function Sidebar({
  devices,
  selected,
  discovery,
  now,
  onSelectionChange,
  onScan,
  onAdd,
}: Props) {
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState(false);
  const [ip, setIp] = useState("");
  const [port, setPort] = useState("");
  const [formError, setFormError] = useState("");
  const anchor = useRef<string | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;
      if (event.key === "/") {
        event.preventDefault();
        searchRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return devices.filter((device) => {
      if (!needle) return true;
      return (
        displayName(device).toLowerCase().includes(needle) ||
        device.ip.includes(needle) ||
        device.model.toLowerCase().includes(needle) ||
        device.family.toLowerCase().includes(needle) ||
        device.kind.toLowerCase().includes(needle)
      );
    });
  }, [devices, query]);
  const lights = visible.filter((device) => !isNetwork(device));
  const nearby = visible.filter((device) => isNetwork(device));

  const scanning = !!discovery?.listening && now - (discovery.lastScanMs || 0) < 1200;
  const online = devices.filter((device) => device.link !== "offline").length;

  function choose(id: string, event: React.MouseEvent) {
    const ids = [...lights, ...nearby].map((device) => device.id);
    if (event.shiftKey && anchor.current) {
      const start = ids.indexOf(anchor.current);
      const end = ids.indexOf(id);
      if (start >= 0 && end >= 0) {
        const [lo, hi] = start < end ? [start, end] : [end, start];
        onSelectionChange(ids.slice(lo, hi + 1));
        return;
      }
    }
    if (event.metaKey || event.ctrlKey) {
      onSelectionChange(
        selected.includes(id) ? selected.filter((item) => item !== id) : [...selected, id],
      );
    } else {
      onSelectionChange([id]);
    }
    anchor.current = id;
  }

  async function submitAddress(event: React.FormEvent) {
    event.preventDefault();
    const parsed = port.trim() === "" ? null : Number(port);
    if (!ip.trim()) {
      setFormError("Enter an IPv4 address.");
      return;
    }
    if (parsed !== null && (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535)) {
      setFormError("Port must be between 1 and 65535.");
      return;
    }
    setFormError("");
    try {
      await onAdd(ip.trim(), parsed);
      setIp("");
      setAdding(false);
    } catch (err) {
      setFormError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <aside className="sidebar">
      <div className="brand">
        <div>
          <p className="brand-kicker">Local network</p>
          <h1>Hearth</h1>
        </div>
        <button className={`scan-button ${scanning ? "is-scanning" : ""}`} onClick={onScan}>
          Scan
        </button>
      </div>

      <p className="discovery-status">
        <span className={`status-dot ${discovery?.listening ? "is-live" : "is-down"}`} />
        {statusText(discovery, online, devices.length)}
      </p>
      {discovery?.lastError ? <p className="discovery-error">{discovery.lastError}</p> : null}

      <label className="search">
        <span className="sr-only">Search devices</span>
        <input
          ref={searchRef}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search devices"
        />
      </label>

      <div className="device-scroll">
        <button
          className={`device-row all-row ${selected.length === 0 ? "is-selected" : ""}`}
          onClick={() => onSelectionChange([])}
        >
          <span className="row-copy">
            <strong>All devices</strong>
            <small>
              {devices.length === 0 ? "Waiting for discovery" : `${online} reachable`}
            </small>
          </span>
        </button>
        {lights.length > 0 ? <p className="group-label">Devices</p> : null}
        {lights.map((device) => (
          <DeviceButton key={device.id} device={device} active={selected.includes(device.id)} onChoose={choose} />
        ))}
        {nearby.length > 0 ? <p className="group-label">On the network</p> : null}
        {nearby.map((device) => (
          <DeviceButton key={device.id} device={device} active={selected.includes(device.id)} onChoose={choose} />
        ))}
        {visible.length === 0 && devices.length > 0 ? (
          <p className="empty-filter">No devices match that search.</p>
        ) : null}
      </div>

      <div className="sidebar-foot">
        {adding ? (
          <form className="add-form" onSubmit={submitAddress}>
            <input
              value={ip}
              onChange={(event) => setIp(event.target.value)}
              placeholder="192.168.1.23"
              aria-label="Device IP address"
              autoFocus
            />
            <input
              value={port}
              onChange={(event) => setPort(event.target.value)}
              aria-label="Port"
              placeholder="Auto"
              className="port-input"
            />
            <div className="add-actions">
              <button type="submit">Add</button>
              <button type="button" className="ghost" onClick={() => setAdding(false)}>
                Cancel
              </button>
            </div>
            {formError ? <p className="form-error">{formError}</p> : null}
          </form>
        ) : (
          <button className="text-button" onClick={() => setAdding(true)}>
            Add by IP address
          </button>
        )}
        <p className="hint">Space toggles the selection. Shift-click selects a range.</p>
      </div>
    </aside>
  );
}

function DeviceButton({
  device,
  active,
  onChoose,
}: {
  device: Device;
  active: boolean;
  onChoose: (id: string, event: React.MouseEvent) => void;
}) {
  const color = deviceColor(device);
  return (
    <button
      className={`device-row ${active ? "is-selected" : ""}`}
      onClick={(event) => onChoose(device.id, event)}
    >
      <span className="swatch" style={{ background: color, ["--bulb" as string]: color }}>
        <LightGlyph model={device.model} kind={device.kind} color={device.power === "on" ? "#1a120c" : "#d9d3cb"} />
      </span>
      <span className="row-copy">
        <strong>{displayName(device)}</strong>
        <small>
          {modelLabel(device)} · {device.ip}
        </small>
      </span>
      <span className={`link-pill link-${device.link}`}>{linkLabel(device.link)}</span>
    </button>
  );
}

function statusText(discovery: DiscoveryStatus | null, online: number, total: number): string {
  if (!discovery) return "Starting network search…";
  if (!discovery.listening) return "Search is not running";
  const where = discovery.interfaces.length ? discovery.interfaces.join(", ") : "this network";
  const mode = discovery.passive ? "Listening" : "Searching";
  if (total === 0) return `${mode} on ${where}`;
  return `${mode} · ${online} of ${total} reachable · ${where}`;
}

function linkLabel(link: string): string {
  if (link === "connected") return "Live";
  if (link === "discovered") return "Seen";
  return "Offline";
}
