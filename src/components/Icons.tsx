import { Canvas, Image, Path2D, type StyleProp, type ViewStyle } from "nsh";
import logoSvg from "../../assets/logo.svg";

export type IconName =
  | "mic"
  | "stop"
  | "pause"
  | "play"
  | "bookmark"
  | "search"
  | "close"
  | "mixed"
  | "export"
  | "settings"
  | "back"
  | "captions"
  | "sun"
  | "moon"
  | "skip-back"
  | "skip-forward"
  | "font-size"
  | "opacity"
  | "resize-corner"
  | "copy"
  | "download"
  | "reset"
  | "eye"
  | "sliders"
  | "wave"
  | "database"
  | "more"
  | "folder"
  | "trash"
  | "volume"
  | "volume-mute";

interface IconSpec {
  stroke?: string[];
  fill?: string[];
  strokeWidth?: number;
  label?: string;
}

const ICONS: Record<IconName, IconSpec> = {
  mic: {
    stroke: [
      "M12 2a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z",
      "M5 10a7 7 0 0 0 14 0",
      "M12 17v5",
      "M8 22h8",
    ],
  },
  stop: {
    fill: ["M6 6h12a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1Z"],
  },
  pause: {
    fill: ["M6 4h4v16H6Z", "M14 4h4v16h-4Z"],
  },
  play: {
    fill: ["M6 4l14 8-14 8Z"],
  },
  bookmark: {
    stroke: ["M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2Z"],
  },
  search: {
    stroke: ["M11 3a8 8 0 1 0 0 16 8 8 0 0 0 0-16Z", "M21 21l-4.35-4.35"],
    strokeWidth: 2,
  },
  close: {
    stroke: ["M18 6L6 18", "M6 6l12 12"],
    strokeWidth: 2,
  },
  mixed: {
    stroke: [
      "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z",
      "M8 21h8",
      "M12 17v4",
      "M9 9v2",
      "M12 7v6",
      "M15 8v4",
    ],
  },
  export: {
    stroke: [
      "M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8",
      "M16 6l-4-4-4 4",
      "M12 2v13",
    ],
  },
  settings: {
    stroke: [
      "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z",
      "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.604.852.997 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z",
    ],
  },
  back: {
    stroke: ["M19 12H5", "M12 19l-7-7 7-7"],
    strokeWidth: 1.9,
  },
  captions: {
    stroke: [
      "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z",
      "M7 15h4",
      "M15 15h2",
      "M7 11h2",
      "M13 11h4",
    ],
  },
  sun: {
    stroke: [
      "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z",
      "M12 2v2",
      "M12 20v2",
      "M4.93 4.93l1.41 1.41",
      "M17.66 17.66l1.41 1.41",
      "M2 12h2",
      "M20 12h2",
      "M6.34 17.66l-1.41 1.41",
      "M19.07 4.93l-1.41 1.41",
    ],
  },
  moon: {
    stroke: ["M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"],
  },
  "skip-back": {
    stroke: ["M3 12a9 9 0 1 0 3-6.7L3 8", "M3 3v5h5"],
    label: "5",
  },
  "skip-forward": {
    stroke: ["M21 12a9 9 0 1 1-3-6.7L21 8", "M21 3v5h-5"],
    label: "5",
  },
  "font-size": {
    stroke: ["M4 7V4h16v3", "M9 20h6", "M12 4v16"],
    strokeWidth: 1.9,
  },
  opacity: {
    stroke: ["M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16Z"],
    fill: ["M12 4v16a8 8 0 0 0 0-16Z"],
  },
  "resize-corner": {
    stroke: ["M5 19 19 5", "M12 19l7-7"],
    strokeWidth: 2,
  },
  copy: {
    stroke: [
      "M11 9h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2Z",
      "M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1",
    ],
  },
  download: {
    stroke: ["M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4", "M7 10l5 5 5-5", "M12 15V3"],
  },
  reset: {
    stroke: ["M3 12a9 9 0 1 0 3-6.7L3 8", "M3 3v5h5"],
  },
  eye: {
    stroke: ["M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8Z", "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z"],
  },
  sliders: {
    stroke: [
      "M4 21v-7",
      "M4 10V3",
      "M12 21v-9",
      "M12 8V3",
      "M20 21v-5",
      "M20 12V3",
      "M1 14h6",
      "M9 8h6",
      "M17 16h6",
    ],
  },
  wave: {
    stroke: ["M2 12h3l2-5 4 10 3-8 2 3h6"],
  },
  database: {
    stroke: [
      "M12 2a9 3 0 1 0 0 6 9 3 0 0 0 0-6Z",
      "M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5",
      "M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3",
    ],
  },
  more: {
    fill: [
      "M5 12a1.5 1.5 0 1 0 3 0 1.5 1.5 0 1 0-3 0Z",
      "M10.5 12a1.5 1.5 0 1 0 3 0 1.5 1.5 0 1 0-3 0Z",
      "M16 12a1.5 1.5 0 1 0 3 0 1.5 1.5 0 1 0-3 0Z",
    ],
  },
  folder: {
    stroke: [
      "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2Z",
    ],
  },
  trash: {
    stroke: ["M3 6h18", "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6", "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"],
  },
  volume: {
    stroke: [
      "M11 5L6 9H2v6h4l5 4V5Z",
      "M15.54 8.46a5 5 0 0 1 0 7.07",
      "M19.07 4.93a10 10 0 0 1 0 14.14",
    ],
  },
  "volume-mute": {
    stroke: ["M11 5L6 9H2v6h4l5 4V5Z", "M23 9l-6 6", "M17 9l6 6"],
  },
};

export function EchoLogo(props: { size?: number; style?: StyleProp<ViewStyle> }) {
  const s = props.size ?? 20;
  return <Image src={logoSvg} style={[{ width: s, height: s, borderRadius: s * 0.22 }, props.style]} />;
}

export function SvgIcon(props: {
  name: IconName;
  size?: number;
  color: string | (() => string);
  filled?: boolean | (() => boolean);
}) {
  const size = props.size ?? 14;
  return (
    <Canvas
      style={{ width: size, height: size, flexShrink: 0 }}
      draw={(cx, box) => {
        const col = typeof props.color === "function" ? props.color() : props.color;
        const isFilled = typeof props.filled === "function" ? props.filled() : Boolean(props.filled);
        const spec = ICONS[props.name];
        const scale = Math.min(box.width, box.height) / 24;
        cx.save();
        cx.scale(scale, scale);
        cx.strokeStyle = col;
        cx.fillStyle = col;
        cx.lineWidth = spec.strokeWidth ?? 1.8;
        cx.lineCap = "round";
        cx.lineJoin = "round";

        if (spec.fill) {
          for (const d of spec.fill) {
            cx.fill(new Path2D(d));
          }
        }
        if (spec.stroke) {
          for (const d of spec.stroke) {
            const p = new Path2D(d);
            if (isFilled && props.name === "bookmark") {
              cx.fill(p);
            }
            cx.stroke(p);
          }
        }
        if (spec.label) {
          cx.font = "600 8.5px system-ui";
          cx.textAlign = "center";
          cx.fillText(spec.label, 12, 15.2);
        }
        cx.restore();
      }}
    />
  );
}
