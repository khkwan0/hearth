import { glyphKind } from "./devices";

type Props = {
  model: string;
  kind?: string;
  color: string;
};

export function LightGlyph({ model, kind, color }: Props) {
  const shape = glyphKind({ model, kind: kind ?? "light" });
  if (shape === "plug") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="9" y="8" width="14" height="16" rx="3" fill={color} />
        <path d="M13 8v-3M19 8v-3" stroke={color} strokeWidth="2" strokeLinecap="round" />
        <circle cx="16" cy="16" r="1.4" fill="#1a120c" opacity="0.4" />
      </svg>
    );
  }
  if (shape === "hub") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="7" y="12" width="18" height="10" rx="2" fill={color} />
        <circle cx="12" cy="17" r="1.2" fill="#1a120c" opacity="0.45" />
        <circle cx="16" cy="17" r="1.2" fill="#1a120c" opacity="0.45" />
        <circle cx="20" cy="17" r="1.2" fill="#1a120c" opacity="0.45" />
      </svg>
    );
  }
  if (shape === "strip") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="4" y="13" width="24" height="6" rx="3" fill={color} />
        <circle cx="9" cy="16" r="1.2" fill="#1a120c" opacity="0.35" />
        <circle cx="14" cy="16" r="1.2" fill="#1a120c" opacity="0.35" />
        <circle cx="19" cy="16" r="1.2" fill="#1a120c" opacity="0.35" />
        <circle cx="24" cy="16" r="1.2" fill="#1a120c" opacity="0.35" />
      </svg>
    );
  }
  if (shape === "tv") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="4" y="8" width="24" height="15" rx="2" fill={color} />
        <path d="M12 26h8M16 23v3" stroke={color} strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    );
  }
  if (shape === "phone") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="11" y="5" width="10" height="22" rx="2.5" fill={color} />
        <path d="M14 8h4" stroke="#1a120c" strokeWidth="1.2" strokeLinecap="round" opacity="0.45" />
      </svg>
    );
  }
  if (shape === "printer") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <path d="M10 8h12v5H10z" fill={color} />
        <rect x="7" y="13" width="18" height="9" rx="2" fill={color} />
        <path d="M11 20h10v5H11z" fill={color} />
      </svg>
    );
  }
  if (shape === "speaker") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="10" y="5" width="12" height="22" rx="3" fill={color} />
        <circle cx="16" cy="12" r="2" fill="#1a120c" opacity="0.4" />
        <circle cx="16" cy="20" r="3" fill="#1a120c" opacity="0.35" />
      </svg>
    );
  }
  if (shape === "computer") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="5" y="7" width="22" height="14" rx="2" fill={color} />
        <path d="M12 25h8M16 21v4" stroke={color} strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    );
  }
  if (shape === "router") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="6" y="14" width="20" height="8" rx="2" fill={color} />
        <path d="M11 14c0-4 2-6 5-6s5 2 5 6" stroke={color} strokeWidth="1.6" fill="none" />
      </svg>
    );
  }
  if (shape === "device") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <circle cx="16" cy="16" r="7" fill="none" stroke={color} strokeWidth="1.8" />
        <circle cx="16" cy="16" r="2" fill={color} />
      </svg>
    );
  }
  if (shape === "ceiling") {
    return (
      <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
        <rect x="6" y="12" width="20" height="8" rx="2" fill={color} />
        <path d="M16 8v4" stroke={color} strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 32 32" className="glyph" aria-hidden="true">
      <circle cx="16" cy="13" r="7" fill={color} />
      <path d="M13 20h6l-1 3h-4z" fill="#efe6da" />
      <path d="M13.5 24.5h5" stroke="#8d8378" strokeWidth="1.4" strokeLinecap="round" />
    </svg>
  );
}
