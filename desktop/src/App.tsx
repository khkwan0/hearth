import { listen } from "@tauri-apps/api/event";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  addDevice,
  inDesktopShell,
  loadDevices,
  loadDiscovery,
  scanNow,
  sendPower,
} from "./api";
import { Detail } from "./components/Detail";
import { Overview } from "./components/Overview";
import { Sidebar } from "./components/Sidebar";
import { displayName, supports } from "./devices";
import { applyLocal, previewDevices } from "./preview";
import type { CommandError, Device, DiscoveryStatus, Transition } from "./types";

type Toast = { id: number; text: string };

export default function App() {
  const [devices, setDevices] = useState<Device[]>([]);
  const [discovery, setDiscovery] = useState<DiscoveryStatus | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [smooth, setSmooth] = useState(true);
  const [now, setNow] = useState(() => Date.now());
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [shellError, setShellError] = useState("");
  const toastId = useRef(1);
  const devicesRef = useRef(devices);
  const selectedRef = useRef(selected);
  const transitionRef = useRef<Transition>({ effect: "smooth", ms: 500 });

  const transition = useMemo<Transition>(
    () => ({ effect: smooth ? "smooth" : "sudden", ms: 500 }),
    [smooth],
  );
  transitionRef.current = transition;
  devicesRef.current = devices;
  selectedRef.current = selected;

  const ordered = useMemo(
    () => [...devices].sort((a, b) => displayName(a).localeCompare(displayName(b)) || a.ip.localeCompare(b.ip)),
    [devices],
  );
  const selectedDevices = ordered.filter((device) => selected.includes(device.id));

  function pushToast(text: string) {
    const id = toastId.current++;
    setToasts((current) => [...current, { id, text }]);
    window.setTimeout(() => {
      setToasts((current) => current.filter((toast) => toast.id !== id));
    }, 4200);
  }

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    const onError = (event: Event) => {
      const text = (event as CustomEvent<string>).detail;
      if (text) pushToast(text);
    };
    const onLocal = (event: Event) => {
      const detail = (event as CustomEvent<{ id: string; method: string; params: unknown[] }>).detail;
      setDevices((current) => applyLocal(current, detail.id, detail.method, detail.params));
    };
    const onScan = () => {
      setDiscovery((current) =>
        current ? { ...current, lastScanMs: Date.now(), listening: true, lastError: null } : current,
      );
    };
    const onAdd = (event: Event) => {
      const detail = (event as CustomEvent<{ id: string; ip: string; port: number }>).detail;
      setDevices((current) => {
        if (current.some((device) => device.ip === detail.ip)) return current;
        return [
          ...current,
          {
            id: detail.id,
            ip: detail.ip,
            port: detail.port,
            model: "color",
            family: "yeelight",
            kind: "light",
            fwVer: "",
            support: [],
            power: "off",
            bright: 100,
            colorMode: 2,
            ct: 4000,
            rgb: 0xffffff,
            hue: 0,
            sat: 0,
            name: "",
            connected: false,
            link: "discovered",
            lastSeenMs: Date.now(),
            portsChecked: false,
            services: [],
          },
        ];
      });
      setSelected([detail.id]);
    };
    window.addEventListener("hearth-error", onError);
    window.addEventListener("hearth-local", onLocal);
    window.addEventListener("hearth-scan", onScan);
    window.addEventListener("hearth-add", onAdd);
    return () => {
      window.removeEventListener("hearth-error", onError);
      window.removeEventListener("hearth-local", onLocal);
      window.removeEventListener("hearth-scan", onScan);
      window.removeEventListener("hearth-add", onAdd);
    };
  }, []);

  useEffect(() => {
    if (!inDesktopShell) {
      setDevices(previewDevices());
      setDiscovery({
        listening: true,
        passive: true,
        port: 1982,
        lastScanMs: Date.now(),
        lastError: null,
        interfaces: ["preview"],
      });
      return;
    }

    let stop = false;
    const stops: Array<() => void> = [];
    let sawDevices = false;
    (async () => {
      try {
        const unlistenDevices = await listen<Device[]>("devices", (event) => {
          sawDevices = true;
          if (!stop) setDevices(event.payload);
        });
        const unlistenDiscovery = await listen<DiscoveryStatus>("discovery", (event) => {
          if (!stop) setDiscovery(event.payload);
        });
        const unlistenError = await listen<CommandError>("command-error", (event) => {
          if (event.payload?.message) pushToast(event.payload.message);
        });
        if (stop) {
          unlistenDevices();
          unlistenDiscovery();
          unlistenError();
          return;
        }
        stops.push(unlistenDevices, unlistenDiscovery, unlistenError);
        const [list, status] = await Promise.all([loadDevices(), loadDiscovery()]);
        if (stop) return;
        if (!sawDevices) setDevices(list);
        setDiscovery(status);
      } catch (err) {
        if (!stop) setShellError(err instanceof Error ? err.message : String(err));
      }
    })();

    return () => {
      stop = true;
      stops.forEach((fn) => fn());
    };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;
      if (event.key !== " " && event.code !== "Space") return;
      event.preventDefault();
      const chosen = selectedRef.current;
      const list =
        chosen.length === 0
          ? devicesRef.current
          : devicesRef.current.filter((device) => chosen.includes(device.id));
      const turnOn = list.some((device) => device.power !== "on");
      for (const device of list) {
        if (supports(device, "set_power")) void sendPower(device.id, turnOn, transitionRef.current);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    setSelected((current) => {
      if (devices.length === 0) return current;
      return current.filter((id) => devices.some((device) => device.id === id));
    });
  }, [devices]);

  return (
    <div className="app">
      <Sidebar
        devices={ordered}
        selected={selected}
        discovery={discovery}
        now={now}
        onSelectionChange={setSelected}
        onScan={() => void scanNow()}
        onAdd={async (ip, port) => {
          const id = await addDevice(ip, port);
          setSelected([id]);
        }}
      />
      <main className="main">
        {!inDesktopShell ? (
          <p className="preview-banner">
            Preview data, so the layout can be reviewed without a device. Launch the desktop app to search this network.
          </p>
        ) : null}
        {shellError ? <p className="preview-banner">{shellError}</p> : null}
        <div className="transition-bar">
          <span>Fade</span>
          <div className="segmented">
            <button className={smooth ? "is-active" : ""} onClick={() => setSmooth(true)}>
              Smooth
            </button>
            <button className={!smooth ? "is-active" : ""} onClick={() => setSmooth(false)}>
              Instant
            </button>
          </div>
        </div>
        {selectedDevices.length === 0 ? (
          <Overview
            devices={ordered}
            discovery={discovery}
            transition={transition}
            onOpen={(id) => setSelected([id])}
          />
        ) : (
          <Detail
            devices={selectedDevices}
            transition={transition}
            now={now}
            onBack={() => setSelected([])}
          />
        )}
      </main>
      <div className="toasts">
        {toasts.map((toast) => (
          <div className="toast" key={toast.id}>
            {toast.text}
          </div>
        ))}
      </div>
    </div>
  );
}
