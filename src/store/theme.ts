//! Vercel Geist dark/light palette tokens and caption color helpers matching `docs/ui-prototype.html`.

export interface EchoPalette {
  stageBg: string;
  canvas: string;
  surface: string;
  surfaceElevated: string;
  surfaceHover: string;
  surfaceActive: string;
  border: string;
  borderStrong: string;
  fg: string;
  fgSecondary: string;
  muted: string;
  mutedDim: string;
  rec: string;
  recSoft: string;
  recBorder: string;
  bookmark: string;
  bookmarkSoft: string;
  bookmarkBorder: string;
  pending: string;
  pendingSoft: string;
  hudBgRgb: string;
  hudDefaultOpacity: number;
  hudBgSolid: string;
  waveIdle: string;
  wavePlayed: string;
  waveHover: string;
  markBg: string;
  markFg: string;
  ok: string;
}

const DARK_PALETTE: EchoPalette = {
  stageBg: "#050507",
  canvas: "#0a0a0a",
  surface: "#111111",
  surfaceElevated: "#141416",
  surfaceHover: "#18181b",
  surfaceActive: "#1d1d21",
  border: "#262626",
  borderStrong: "#3a3a3f",
  fg: "#ededed",
  fgSecondary: "#b4b4bc",
  muted: "#888888",
  mutedDim: "#5c5c63",
  rec: "#e5484d",
  recSoft: "rgba(229, 72, 77, 0.14)",
  recBorder: "rgba(229, 72, 77, 0.36)",
  bookmark: "#f5a623",
  bookmarkSoft: "rgba(245, 166, 35, 0.14)",
  bookmarkBorder: "rgba(245, 166, 35, 0.32)",
  pending: "#60a5fa",
  pendingSoft: "rgba(96, 165, 250, 0.14)",
  hudBgRgb: "12, 12, 14",
  hudDefaultOpacity: 55,
  hudBgSolid: "#0c0c0e",
  waveIdle: "#2d2d32",
  wavePlayed: "#e5e5ea",
  waveHover: "#52525b",
  markBg: "rgba(245, 166, 35, 0.24)",
  markFg: "#fde68a",
  ok: "#22c55e",
};

const LIGHT_PALETTE: EchoPalette = {
  stageBg: "#ececef",
  canvas: "#fafafa",
  surface: "#ffffff",
  surfaceElevated: "#ffffff",
  surfaceHover: "#f4f4f6",
  surfaceActive: "#ececf0",
  border: "#e4e4e7",
  borderStrong: "#d4d4d8",
  fg: "#111111",
  fgSecondary: "#3f3f46",
  muted: "#666666",
  mutedDim: "#9ca3af",
  rec: "#dc2626",
  recSoft: "rgba(220, 38, 38, 0.10)",
  recBorder: "rgba(220, 38, 38, 0.30)",
  bookmark: "#d97706",
  bookmarkSoft: "rgba(217, 119, 6, 0.12)",
  bookmarkBorder: "rgba(217, 119, 6, 0.30)",
  pending: "#0284c7",
  pendingSoft: "rgba(2, 132, 199, 0.10)",
  hudBgRgb: "250, 250, 250",
  hudDefaultOpacity: 60,
  hudBgSolid: "#ffffff",
  waveIdle: "#d4d4d8",
  wavePlayed: "#18181b",
  waveHover: "#a1a1aa",
  markBg: "rgba(245, 158, 11, 0.22)",
  markFg: "#78350f",
  ok: "#16a34a",
};

export function palette(theme: string): EchoPalette {
  return theme === "light" ? LIGHT_PALETTE : DARK_PALETTE;
}

export const FINAL_COLOR_SWATCHES: readonly { hex: string; label: string }[] = [
  { hex: "#ededed", label: "默认亮白" },
  { hex: "#f5f0e6", label: "暖白" },
  { hex: "#4ade80", label: "护眼绿" },
  { hex: "#facc15", label: "亮黄" },
  { hex: "#111111", label: "深黑" },
];

export const PENDING_COLOR_SWATCHES: readonly { hex: string; label: string }[] = [
  { hex: "#60a5fa", label: "默认天蓝" },
  { hex: "#2dd4bf", label: "青绿" },
  { hex: "#f5a623", label: "琥珀黄" },
  { hex: "#a78bfa", label: "淡紫" },
  { hex: "#888888", label: "中性灰" },
];

export const HUD_FONT_SIZES: Record<"sm" | "md" | "lg", number> = {
  sm: 12.5,
  md: 14,
  lg: 16.5,
};
