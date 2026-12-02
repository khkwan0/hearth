import { useEffect, useRef, useState } from "react";
import { channelsCss, hsvToChannels } from "../color";

const SIZE = 232;
const SCALE = 2;
const INNER = SIZE * 0.28;
const OUTER = SIZE * 0.48;

type Props = {
  hue: number;
  sat: number;
  onChange: (hue: number, sat: number) => void;
  onSettle?: () => void;
};

export function ColorWheel({ hue, sat, onChange, onSettle }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const dragging = useRef(false);
  const [local, setLocal] = useState<{ hue: number; sat: number } | null>(null);
  const shown = local ?? { hue, sat };

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const pixels = ctx.createImageData(SIZE * SCALE, SIZE * SCALE);
    const data = pixels.data;
    const cx = (SIZE * SCALE) / 2;
    const cy = (SIZE * SCALE) / 2;
    const inner = INNER * SCALE;
    const outer = OUTER * SCALE;
    for (let y = 0; y < SIZE * SCALE; y += 1) {
      for (let x = 0; x < SIZE * SCALE; x += 1) {
        const dx = x - cx;
        const dy = y - cy;
        const dist = Math.hypot(dx, dy);
        const index = (y * SIZE * SCALE + x) * 4;
        if (dist < inner || dist > outer) {
          data[index + 3] = 0;
          continue;
        }
        const angle = ((Math.atan2(dy, dx) * 180) / Math.PI + 360) % 360;
        const saturation = ((dist - inner) / (outer - inner)) * 100;
        const [red, green, blue] = hsvToChannels(angle, saturation, 100);
        data[index] = red;
        data[index + 1] = green;
        data[index + 2] = blue;
        data[index + 3] = 255;
      }
    }
    ctx.putImageData(pixels, 0, 0);
  }, []);

  useEffect(() => {
    if (!dragging.current) setLocal(null);
  }, [hue, sat]);

  function readPoint(event: React.PointerEvent<HTMLDivElement>) {
    const bounds = event.currentTarget.getBoundingClientRect();
    const x = ((event.clientX - bounds.left) / bounds.width) * SIZE;
    const y = ((event.clientY - bounds.top) / bounds.height) * SIZE;
    const dx = x - SIZE / 2;
    const dy = y - SIZE / 2;
    const dist = Math.hypot(dx, dy);
    if (dist < INNER || dist > OUTER + 8) return null;
    const clamped = Math.max(INNER, Math.min(OUTER, dist));
    const nextHue = Math.round(((Math.atan2(dy, dx) * 180) / Math.PI + 360) % 360) % 360;
    const nextSat = Math.round(((clamped - INNER) / (OUTER - INNER)) * 100);
    return { hue: nextHue, sat: Math.max(0, Math.min(100, nextSat)) };
  }

  function commit(next: { hue: number; sat: number }) {
    setLocal(next);
    onChange(next.hue, next.sat);
  }

  const radians = (shown.hue * Math.PI) / 180;
  const dist = INNER + (shown.sat / 100) * (OUTER - INNER);
  const markerX = SIZE / 2 + Math.cos(radians) * dist;
  const markerY = SIZE / 2 + Math.sin(radians) * dist;
  const [red, green, blue] = hsvToChannels(shown.hue, shown.sat, 100);
  const css = channelsCss([red, green, blue], 1);

  return (
    <div
      className="wheel"
      style={{ width: SIZE, height: SIZE }}
      onPointerDown={(event) => {
        const next = readPoint(event);
        if (!next) return;
        dragging.current = true;
        event.currentTarget.setPointerCapture(event.pointerId);
        commit(next);
      }}
      onPointerMove={(event) => {
        if (!dragging.current) return;
        const next = readPoint(event);
        if (next) commit(next);
      }}
      onPointerUp={() => {
        dragging.current = false;
        onSettle?.();
      }}
    >
      <canvas ref={canvasRef} width={SIZE * SCALE} height={SIZE * SCALE} />
      <div className="wheel-hole" style={{ background: css }} />
      <div className="wheel-marker" style={{ left: markerX, top: markerY, background: css }} />
    </div>
  );
}
