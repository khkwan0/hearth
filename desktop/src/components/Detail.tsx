import { useEffect, useRef, useState } from "react";
import {
  flushThrottle,
  sendBright,
  sendCode,
  sendCt,
  sendHsv,
  sendKey,
  sendName,
  sendPair,
  sendPower,
  sendRgb,
  sendVolume,
} from "../api";
import { activeHueSat, deviceColor, hsvToChannels, kelvinToChannels, packRgb } from "../color";
import {
  displayName,
  isNetwork,
  isOn,
  isPrinter,
  isScreen,
  modelLabel,
  serviceLabel,
  seenLabel,
  supports,
  supportsColor,
  supportsTemperature,
} from "../devices";
import type { Device, Transition } from "../types";
import { ColorWheel } from "./ColorWheel";

type Props = {
  devices: Device[];
  transition: Transition;
  now: number;
  onBack: () => void;
};

const WHITE_SCENES = [
  { name: "Candle", ct: 2000, bright: 18 },
  { name: "Warm", ct: 2700, bright: 70 },
  { name: "Read", ct: 4000, bright: 100 },
  { name: "Neutral", ct: 4500, bright: 85 },
  { name: "Daylight", ct: 5600, bright: 100 },
  { name: "Cool", ct: 6500, bright: 90 },
];

const COLOR_SCENES = [
  { name: "Ember", hue: 18, sat: 90 },
  { name: "Leaf", hue: 130, sat: 75 },
  { name: "Lagoon", hue: 190, sat: 70 },
  { name: "Iris", hue: 275, sat: 75 },
];

export function Detail({ devices, transition, now, onBack }: Props) {
  const single = devices.length === 1 ? devices[0] : null;
  const primary = devices[0];
  const selectionKey = devices.map((device) => device.id).join("|");
  const colorOk = devices.some(supportsColor);
  const whiteOk = devices.some(supportsTemperature);
  const [tab, setTab] = useState<"color" | "white">(colorOk ? "color" : "white");

  useEffect(() => {
    setTab(colorOk ? "color" : "white");
  }, [selectionKey, colorOk]);
  const brightOk = devices.some((device) => supports(device, "set_bright"));
  const hs = activeHueSat(primary);
  const mixedPower = devices.some(isOn) && devices.some((device) => !isOn(device));
  const sameBright = devices.every((device) => device.bright === primary.bright);
  const draggingBright = useRef(false);
  const [localBright, setLocalBright] = useState<number | null>(null);
  const [localCt, setLocalCt] = useState<number | null>(null);
  const bright = localBright ?? (sameBright ? primary.bright : Math.round(average(devices.map((device) => device.bright))));
  const ct = localCt ?? primary.ct;

  useEffect(() => {
    if (!draggingBright.current) setLocalBright(null);
  }, [devices]);

  function paint(hue: number, sat: number) {
    for (const device of devices) {
      if (supports(device, "set_hsv")) sendHsv(device.id, hue, sat, transition);
      else if (supports(device, "set_rgb")) {
        const [red, green, blue] = hsvToChannels(hue, sat, 100);
        sendRgb(device.id, packRgb(red, green, blue), transition);
      }
    }
  }

  function finishPaint() {
    for (const device of devices) {
      flushThrottle(`hsv:${device.id}`);
      flushThrottle(`rgb:${device.id}`);
    }
  }

  function applyScene(scene: { ct: number; bright: number }) {
    for (const device of devices) {
      if (supportsTemperature(device)) sendCt(device.id, scene.ct, transition);
      if (supports(device, "set_bright")) sendBright(device.id, scene.bright, transition);
    }
    for (const device of devices) {
      flushThrottle(`ct:${device.id}`);
      flushThrottle(`bright:${device.id}`);
    }
    setLocalCt(scene.ct);
    setLocalBright(scene.bright);
  }

  if (devices.every(isPrinter)) {
    return <PrinterStage devices={devices} now={now} onBack={onBack} />;
  }

  if (devices.every(isScreen)) {
    return <ScreenStage devices={devices} now={now} transition={transition} onBack={onBack} />;
  }

  if (devices.every(isNetwork)) {
    return (
      <section className="stage">
        <header className="stage-head">
          <div>
            <button className="back-link" onClick={onBack}>
              All devices
            </button>
            <h2>{single ? displayName(single) : `${devices.length} devices`}</h2>
            <p className="stage-sub">
              {single
                ? `${modelLabel(single)} · ${single.ip} · seen ${seenLabel(single.lastSeenMs, now)}`
                : "These are on the network. Hearth can see them, not control them."}
            </p>
          </div>
        </header>
        <div className="detail-layout">
          <section className="hero-card">
            <div className="orb" />
            <div className="hero-readout">
              <span>{single ? modelLabel(single) : "On the network"}</span>
            </div>
            <p className="muted">{single ? hostNote(single) : "None of the selected hosts can be controlled from here."}</p>
          </section>
          {single ? (
            <section className="control-card">
              <h3>Open ports</h3>
              <PortList device={single} />
              <p className="stage-sub">
                {single.ip}
                {single.port ? `:${single.port}` : ""}
              </p>
            </section>
          ) : null}
        </div>
      </section>
    );
  }

  return (
    <section className="stage">
      <header className="stage-head">
        <div>
          <button className="back-link" onClick={onBack}>
            All devices
          </button>
          {single ? (
            supports(single, "set_name") ? (
              <NameField device={single} />
            ) : (
              <h2>{displayName(single)}</h2>
            )
          ) : (
            <h2>
              {devices.length} device{devices.length === 1 ? "" : "s"}
            </h2>
          )}
          <p className="stage-sub">
            {single
              ? single.support.includes("locked")
                ? `${modelLabel(single)} · ${single.ip} · password protected`
                : supports(single, "pair")
                  ? `${modelLabel(single)} · ${single.ip} · press the link button, then Pair`
                  : `${modelLabel(single)} · ${single.ip}:${single.port} · seen ${seenLabel(single.lastSeenMs, now)}`
              : "Adjustments go to every selected device that supports them."}
          </p>
        </div>
        {single && supports(single, "pair") ? (
          <button className="power-large" onClick={() => void sendPair(single.id)}>
            <span>Pair</span>
            <small>Press the button on the Hue bridge first</small>
          </button>
        ) : single && supports(single, "set_power") ? (
          <button
            className={`power-large ${isOn(single) ? "is-on" : ""}`}
            onClick={() => void sendPower(single.id, !isOn(single), transition)}
          >
            <span>{isOn(single) ? "On" : "Off"}</span>
            <small>{single.link === "connected" ? "Connected" : single.link === "discovered" ? "Seen on the network" : "Offline"}</small>
          </button>
        ) : !single ? (
          <div className="head-actions">
            <button onClick={() => devices.forEach((device) => void sendPower(device.id, true, transition))}>
              Turn on
            </button>
            <button
              className="ghost"
              onClick={() => devices.forEach((device) => void sendPower(device.id, false, transition))}
            >
              Turn off
            </button>
          </div>
        ) : null}
      </header>

      <div className="detail-layout">
        <section className="hero-card" style={{ ["--bulb" as string]: deviceColor(primary, false) }}>
          <div className={`orb ${single && isOn(single) ? "is-on" : devices.some(isOn) ? "is-on" : ""}`} />
          <div className="hero-readout">
            <span>{mixedPower ? "Mixed" : devices.every(isOn) ? "On" : "Off"}</span>
            {brightOk ? <strong>{Math.round(bright)}%</strong> : null}
          </div>
          {brightOk ? (
            <label className="slider-block">
              <span>Brightness</span>
              <input
                type="range"
                min={1}
                max={100}
                value={bright}
                style={{ ["--track" as string]: deviceColor(primary, false) }}
                onPointerDown={() => {
                  draggingBright.current = true;
                }}
                onChange={(event) => {
                  const value = Number(event.target.value);
                  setLocalBright(value);
                  for (const device of devices) {
                    if (supports(device, "set_bright")) sendBright(device.id, value, transition);
                  }
                }}
                onPointerUp={() => {
                  draggingBright.current = false;
                  for (const device of devices) flushThrottle(`bright:${device.id}`);
                }}
              />
            </label>
          ) : (
            <p className="muted">This device has no brightness control.</p>
          )}
        </section>

        <section className="control-card">
          {colorOk && whiteOk ? (
            <div className="tabs" role="tablist">
              <button className={tab === "color" ? "is-active" : ""} onClick={() => setTab("color")}>
                Color
              </button>
              <button className={tab === "white" ? "is-active" : ""} onClick={() => setTab("white")}>
                White
              </button>
            </div>
          ) : (
            <h3>{colorOk ? "Color" : "White"}</h3>
          )}

          {tab === "color" && colorOk ? (
            <div className="color-layout">
              <ColorWheel hue={hs.hue} sat={hs.sat} onChange={paint} onSettle={finishPaint} />
              <div className="preset-col">
                <p className="eyebrow">Colors</p>
                <div className="preset-list">
                  {COLOR_SCENES.map((scene) => (
                    <button key={scene.name} className="preset" onClick={() => paint(scene.hue, scene.sat)}>
                      <i style={{ background: hueCss(scene.hue, scene.sat) }} />
                      {scene.name}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          ) : null}

          {(tab === "white" || !colorOk) && whiteOk ? (
            <div className="white-layout">
              <label className="slider-block ct-slider">
                <span>Temperature · {ct}K</span>
                <input
                  type="range"
                  min={1700}
                  max={6500}
                  value={ct}
                  onChange={(event) => {
                    const value = Number(event.target.value);
                    setLocalCt(value);
                    for (const device of devices) {
                      if (supportsTemperature(device)) sendCt(device.id, value, transition);
                    }
                  }}
                  onPointerUp={() => {
                    for (const device of devices) flushThrottle(`ct:${device.id}`);
                  }}
                />
              </label>
              <div className="preset-list">
                {WHITE_SCENES.map((scene) => (
                  <button key={scene.name} className="preset" onClick={() => applyScene(scene)}>
                    <i style={{ background: kelvinCss(scene.ct) }} />
                    {scene.name}
                  </button>
                ))}
              </div>
            </div>
          ) : null}

          {!colorOk && !whiteOk ? (
            <p className="muted">
              {single?.support.includes("locked")
                ? "This device is password protected, so Hearth cannot control it."
                : supports(primary, "pair")
                  ? "Pairing talks to the bridge on this network. The lights show up after it accepts."
                  : brightOk
                    ? "Power and brightness only."
                    : "Power only."}
            </p>
          ) : null}
        </section>
      </div>

      {single ? (
        <dl className="specs">
          <div>
            <dt>Model</dt>
            <dd>{single.model || "Unknown"}</dd>
          </div>
          <div>
            <dt>Firmware</dt>
            <dd>{single.fwVer || "—"}</dd>
          </div>
          <div>
            <dt>Address</dt>
            <dd>
              {single.ip}:{single.port}
            </dd>
          </div>
          <div>
            <dt>Identifier</dt>
            <dd>{single.id}</dd>
          </div>
          <div>
            <dt>Capabilities</dt>
            <dd>{capabilityText(single)}</dd>
          </div>
          <div>
            <dt>Open ports</dt>
            <dd>{single.services.length ? single.services.map(serviceLabel).join(", ") : single.portsChecked ? "None of the common ones" : "Checking…"}</dd>
          </div>
        </dl>
      ) : null}
    </section>
  );
}

function PrinterStage({ devices, now, onBack }: { devices: Device[]; now: number; onBack: () => void }) {
  const single = devices.length === 1 ? devices[0] : null;
  const primary = devices[0];
  return (
    <section className="stage">
      <header className="stage-head">
        <div>
          <button className="back-link" onClick={onBack}>
            All devices
          </button>
          <h2>{single ? displayName(single) : `${devices.length} printers`}</h2>
          <p className="stage-sub">
            {single
              ? `${modelLabel(single)} · ${single.ip} · seen ${seenLabel(single.lastSeenMs, now)}`
              : "Status comes from IPP. Hearth does not submit print jobs."}
          </p>
        </div>
      </header>
      <div className="detail-layout">
        <section className="hero-card">
          <div className="orb" />
          <div className="hero-readout">
            <span>{primary.fwVer || "Printer"}</span>
          </div>
          <p className="muted">Hearth reads this printer over IPP. Toner and state update while the app is open.</p>
        </section>
        {single ? (
          <section className="control-card">
            <h3>Open ports</h3>
            <PortList device={single} />
          </section>
        ) : null}
      </div>
    </section>
  );
}

function ScreenStage({
  devices,
  now,
  transition,
  onBack,
}: {
  devices: Device[];
  now: number;
  transition: Transition;
  onBack: () => void;
}) {
  const single = devices.length === 1 ? devices[0] : null;
  const primary = devices[0];
  const paired = devices.some((device) => supports(device, "set_power"));
  const needsCode = devices.some((device) => supports(device, "pair"));
  const volume = devices.some((device) => supports(device, "set_bright"));
  const [code, setCode] = useState("");
  const dragging = useRef(false);
  const [localBright, setLocalBright] = useState<number | null>(null);
  const bright = localBright ?? primary.bright;

  useEffect(() => {
    if (!dragging.current) setLocalBright(null);
  }, [devices]);

  return (
    <section className="stage">
      <header className="stage-head">
        <div>
          <button className="back-link" onClick={onBack}>
            All devices
          </button>
          <h2>{single ? displayName(single) : `${devices.length} screens`}</h2>
          <p className="stage-sub">
            {single
              ? `${modelLabel(single)} · ${single.ip} · seen ${seenLabel(single.lastSeenMs, now)}`
              : "Buttons go to every selected screen that supports them."}
          </p>
        </div>
        {paired ? (
          <button
            className={`power-large ${devices.every(isOn) ? "is-on" : ""}`}
            onClick={() => devices.forEach((device) => void sendPower(device.id, !isOn(device), transition))}
          >
            <span>{devices.every(isOn) ? "On" : "Off"}</span>
            <small>{single?.power === "on" ? "Active" : "Standby"}</small>
          </button>
        ) : null}
      </header>
      <div className="detail-layout">
        <section className="hero-card" style={{ ["--bulb" as string]: deviceColor(primary, false) }}>
          <div className={`orb ${devices.some(isOn) ? "is-on" : ""}`} />
          <div className="hero-readout">
            <span>{devices.every(isOn) ? "On" : devices.some(isOn) ? "Mixed" : "Standby"}</span>
            {volume && paired ? <strong>{Math.round(bright)}%</strong> : null}
          </div>
          {volume && paired ? (
            <label className="slider-block">
              <span>Volume</span>
              <input
                type="range"
                min={0}
                max={100}
                value={bright}
                onPointerDown={() => {
                  dragging.current = true;
                }}
                onChange={(event) => {
                  const value = Number(event.target.value);
                  setLocalBright(value);
                  for (const device of devices) {
                    if (supports(device, "set_bright")) sendBright(device.id, value, transition);
                  }
                }}
                onPointerUp={() => {
                  dragging.current = false;
                  for (const device of devices) flushThrottle(`bright:${device.id}`);
                }}
              />
            </label>
          ) : (
            <p className="muted">
              {needsCode
                ? "Pairing shows a code on the TV. Type that code here."
                : "Volume is the buttons on the right."}
            </p>
          )}
        </section>
        <section className="control-card">
          {needsCode ? (
            <form
              className="pair-row"
              onSubmit={(event) => {
                event.preventDefault();
                for (const device of devices) {
                  if (supports(device, "pair")) void sendCode(device.id, code);
                }
                setCode("");
              }}
            >
              <button
                type="button"
                onClick={() => devices.forEach((device) => supports(device, "pair") && void sendPair(device.id))}
              >
                Show code on TV
              </button>
              <input
                value={code}
                aria-label="Code shown on the TV"
                placeholder="Code"
                onChange={(event) => setCode(event.target.value)}
              />
              <button type="submit">Send code</button>
            </form>
          ) : null}
          {paired ? (
            <>
              <h3>Remote</h3>
              <div className="remote-pad">
                <span />
                <button onClick={() => press(devices, "up")}>Up</button>
                <span />
                <button onClick={() => press(devices, "left")}>Left</button>
                <button onClick={() => press(devices, "ok")}>OK</button>
                <button onClick={() => press(devices, "right")}>Right</button>
                <span />
                <button onClick={() => press(devices, "down")}>Down</button>
                <span />
              </div>
              <div className="remote-row">
                <button onClick={() => press(devices, "back")}>Back</button>
                <button onClick={() => press(devices, "home")}>Home</button>
                <button onClick={() => press(devices, "play")}>Play</button>
                <button onClick={() => press(devices, "pause")}>Pause</button>
              </div>
              <div className="remote-row">
                <button onClick={() => volumePress(devices, "volume_down")}>Vol −</button>
                <button onClick={() => volumePress(devices, "mute")}>Mute</button>
                <button onClick={() => volumePress(devices, "volume_up")}>Vol +</button>
              </div>
            </>
          ) : null}
        </section>
      </div>
    </section>
  );
}

function press(devices: Device[], key: string) {
  for (const device of devices) {
    if (supports(device, "key")) void sendKey(device.id, key);
  }
}

function volumePress(devices: Device[], direction: "volume_up" | "volume_down" | "mute") {
  for (const device of devices) {
    if (supports(device, direction) || supports(device, "key")) void sendVolume(device.id, direction);
  }
}

function hostNote(device: Device): string {
  if (device.services.some((service) => service.includes("Plex"))) {
    return "Plex is running here, but controlling playback needs a Plex account token.";
  }
  switch (device.kind) {
    case "phone":
      return "Phones on this network only announce themselves. There is no remote-control protocol Hearth can use.";
    case "computer":
      return "This computer is reachable. AirPlay and SSH are not controls for the machine.";
    case "router":
      return "This is the network gateway. Hearth does not change router settings.";
    case "tv":
      return "Hearth did not find a remote protocol on this TV.";
    default:
      return "Hearth found this host nearby. It does not speak a light, plug, TV, or printer protocol.";
  }
}

function PortList({ device }: { device: Device }) {
  if (!device.portsChecked) return <p className="stage-sub">Checking the usual service ports…</p>;
  if (device.services.length === 0) return <p className="stage-sub">None of the usual service ports answered.</p>;
  return (
    <div className="port-list">
      {device.services.map((service) => (
        <span className="port-chip" key={service}>
          {serviceLabel(service)}
        </span>
      ))}
    </div>
  );
}

function NameField({ device }: { device: Device }) {
  const focused = useRef(false);
  const [draft, setDraft] = useState(device.name);

  useEffect(() => {
    if (!focused.current) setDraft(device.name);
  }, [device.name]);

  function commit() {
    const next = draft.trim();
    if (next && next !== device.name) void sendName(device.id, next);
  }

  return (
    <input
      className="name-input"
      aria-label="Light name"
      placeholder={displayName(device)}
      value={draft}
      onFocus={() => {
        focused.current = true;
      }}
      onBlur={() => {
        focused.current = false;
        commit();
      }}
      onChange={(event) => setDraft(event.target.value)}
      onKeyDown={(event) => {
        if (event.key === "Enter") event.currentTarget.blur();
      }}
    />
  );
}

function capabilityText(device: Device): string {
  if (device.support.includes("locked")) return "Password protected";
  if (device.support.includes("pair")) return "Pair the Hue bridge";
  if (device.support.length === 0) return "Reported after the light connects";
  const parts = [
    supports(device, "set_power") ? "power" : null,
    supports(device, "set_bright") ? "brightness" : null,
    supportsColor(device) ? "color" : null,
    supportsTemperature(device) ? "temperature" : null,
  ].filter(Boolean);
  return parts.join(", ");
}

function average(values: number[]): number {
  if (values.length === 0) return 1;
  return values.reduce((sum, value) => sum + value, 0) / values.length;
}

function hueCss(hue: number, sat: number): string {
  return `hsl(${hue} ${sat}% 55%)`;
}

function kelvinCss(ct: number): string {
  const [red, green, blue] = kelvinToChannels(ct);
  return `rgb(${red}, ${green}, ${blue})`;
}
