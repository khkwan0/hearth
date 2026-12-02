import { useEffect, useRef, useState } from "react";
import { flushThrottle, sendBright, sendPair, sendPower } from "../api";
import { deviceColor } from "../color";
import { displayName, isNetwork, isOn, modelLabel, serviceLabel, supports } from "../devices";
import { LightGlyph } from "../glyphs";
import type { Device, DiscoveryStatus, Transition } from "../types";

type Props = {
  devices: Device[];
  discovery: DiscoveryStatus | null;
  transition: Transition;
  onOpen: (id: string) => void;
};

export function Overview({ devices, discovery, transition, onOpen }: Props) {
  const lights = devices.filter((device) => !isNetwork(device));
  const nearby = devices.filter((device) => isNetwork(device));
  const reachable = lights.filter((device) => device.link !== "offline");

  function setAll(on: boolean) {
    for (const device of reachable) {
      if (supports(device, "set_power")) void sendPower(device.id, on, transition);
    }
  }

  return (
    <section className="stage">
      <header className="stage-head">
        <div>
          <p className="eyebrow">Overview</p>
          <h2>{nearby.length && !lights.length ? "On the network" : "All devices"}</h2>
        </div>
        <div className="head-actions">
          <button onClick={() => setAll(true)} disabled={reachable.length === 0}>
            All on
          </button>
          <button className="ghost" onClick={() => setAll(false)} disabled={reachable.length === 0}>
            All off
          </button>
        </div>
      </header>

      {devices.length === 0 ? (
        <EmptyState discovery={discovery} />
      ) : (
        <>
          {lights.length > 0 ? (
            <DeviceSection title={nearby.length ? "Devices" : ""} devices={lights} transition={transition} onOpen={onOpen} />
          ) : null}
          {nearby.length > 0 ? (
            <DeviceSection title="On the network" devices={nearby} transition={transition} onOpen={onOpen} />
          ) : null}
        </>
      )}
    </section>
  );
}

function DeviceSection({
  title,
  devices,
  transition,
  onOpen,
}: {
  title: string;
  devices: Device[];
  transition: Transition;
  onOpen: (id: string) => void;
}) {
  return (
    <div className="section-block">
      {title ? <h3>{title}</h3> : null}
      <div className="card-grid">
        {devices.map((device) => (
          <LightCard key={device.id} device={device} transition={transition} onOpen={() => onOpen(device.id)} />
        ))}
      </div>
    </div>
  );
}

function LightCard({
  device,
  transition,
  onOpen,
}: {
  device: Device;
  transition: Transition;
  onOpen: () => void;
}) {
  const color = deviceColor(device);
  const dragging = useRef(false);
  const [localBright, setLocalBright] = useState<number | null>(null);
  const bright = localBright ?? device.bright;

  useEffect(() => {
    if (!dragging.current && localBright != null && device.bright === localBright) {
      setLocalBright(null);
    }
  }, [device.bright, localBright]);

  return (
    <article
      className={`light-card ${isOn(device) ? "is-on" : "is-off"} link-${device.link}`}
      style={{ ["--bulb" as string]: color }}
    >
      <button className="card-main" onClick={onOpen}>
        <span className="card-top">
          <LightGlyph model={device.model} kind={device.kind} color={isOn(device) ? "#24180f" : "#d9d3cb"} />
          <span className={`link-pill link-${device.link}`}>
            {device.link === "connected" ? "Live" : device.link === "discovered" ? "Seen" : "Offline"}
          </span>
        </span>
        <span className="card-name">{displayName(device)}</span>
        <span className="card-meta">
          {modelLabel(device)} · {device.ip}
        </span>
      </button>
      <div className="card-controls">
        {supports(device, "pair") ? (
          <button className="power-mini" onClick={() => void sendPair(device.id)}>
            Pair
          </button>
        ) : supports(device, "set_power") ? (
          <button
            className={`power-mini ${isOn(device) ? "is-on" : ""}`}
            onClick={() => void sendPower(device.id, !isOn(device), transition)}
          >
            {isOn(device) ? "On" : "Off"}
          </button>
        ) : (
          <span className="muted">
            {device.support.includes("locked")
              ? "Password protected"
              : isNetwork(device)
                ? device.services.length
                  ? device.services.map(serviceLabel).join(", ")
                  : device.portsChecked
                    ? "No common ports open"
                    : "Checking ports…"
                : device.family === "printer"
                  ? device.fwVer || "Printer"
                  : "No switch"}
          </span>
        )}
        {supports(device, "set_bright") ? (
        <label className="mini-bright">
          <span>{bright}%</span>
          <input
            type="range"
            min={1}
            max={100}
            value={bright}
            aria-label={`${displayName(device)} brightness`}
            onPointerDown={() => {
              dragging.current = true;
            }}
            onChange={(event) => {
              const value = Number(event.target.value);
              setLocalBright(value);
              if (supports(device, "set_bright")) sendBright(device.id, value, transition);
            }}
            onPointerUp={() => {
              dragging.current = false;
              flushThrottle(`bright:${device.id}`);
            }}
            onKeyUp={() => flushThrottle(`bright:${device.id}`)}
          />
        </label>
        ) : null}
      </div>
    </article>
  );
}

function EmptyState({ discovery }: { discovery: DiscoveryStatus | null }) {
  const failed = discovery && !discovery.listening;
  return (
    <div className="empty-state">
      <div className="empty-bulb" />
      <h3>{failed ? "The search socket did not open" : "Looking for devices"}</h3>
      <p>
        {failed
          ? discovery.lastError || "UDP discovery could not start on this computer."
          : "Lights, plugs, TVs, and printers show up here when Hearth can speak to them. Other hosts stay under On the network. Yeelight still needs LAN Control turned on in its phone app."}
      </p>
    </div>
  );
}
