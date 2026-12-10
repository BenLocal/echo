import type { ImageAsset } from "nsh";
import type { TrayTitleRun } from "nsh/desktop";
import type { RecState } from "../store/app";

const ICON_SIZE = 44;
const SCALE = ICON_SIZE / 24;

// Exact geometry from assets/tray.svg (24x24 viewBox) scaled to 44x44 Retina pixels.
const DOT_CX = 6 * SCALE;
const DOT_CY = 12 * SCALE;
const DOT_R = 2.2 * SCALE;

const ARC1_R = 5 * SCALE;
const ARC1_DX = Math.sqrt(5 * 5 - 3.5 * 3.5);
const ARC1_CX = (11 - ARC1_DX) * SCALE;
const ARC1_HALF_ANGLE = Math.atan2(3.5, ARC1_DX);

const ARC2_R = 9.5 * SCALE;
const ARC2_DX = Math.sqrt(9.5 * 9.5 - 6.5 * 6.5);
const ARC2_CX = (15 - ARC2_DX) * SCALE;
const ARC2_HALF_ANGLE = Math.atan2(6.5, ARC2_DX);

const ARC_HALF_STROKE = 1.0 * SCALE; // stroke-width="2"

type Rgb = readonly [number, number, number];

const MUTED_GRAY: Rgb = [142, 142, 147];
const IDLE_DOT: Rgb = [156, 163, 175];
const GREEN: Rgb = [34, 197, 94];
const BRIGHT_GREEN: Rgb = [74, 222, 128];
const AMBER: Rgb = [245, 166, 35];
const ORANGE: Rgb = [249, 115, 22];
const RED: Rgb = [229, 72, 77];

export type TrayIconMode = "idle" | "recording" | "testing";

interface StripeStyle {
  rgb: Rgb;
  alpha: number;
}

const QUIET_STRIPES: readonly [StripeStyle, StripeStyle] = [
  { rgb: MUTED_GRAY, alpha: 0.42 },
  { rgb: MUTED_GRAY, alpha: 0.28 },
];

const STRIPE_FRAMES: readonly [StripeStyle, StripeStyle][] = [
  [{ rgb: GREEN, alpha: 1.0 }, { rgb: MUTED_GRAY, alpha: 0.35 }],
  [{ rgb: BRIGHT_GREEN, alpha: 1.0 }, { rgb: GREEN, alpha: 0.65 }],
  [{ rgb: GREEN, alpha: 1.0 }, { rgb: BRIGHT_GREEN, alpha: 1.0 }],
  [{ rgb: GREEN, alpha: 1.0 }, { rgb: AMBER, alpha: 1.0 }],
  [{ rgb: AMBER, alpha: 1.0 }, { rgb: ORANGE, alpha: 1.0 }],
  [{ rgb: ORANGE, alpha: 1.0 }, { rgb: RED, alpha: 1.0 }],
];

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    t[i] = c >>> 0;
  }
  return t;
})();

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    crc = CRC_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function writeU32BE(buf: Uint8Array, offset: number, val: number): void {
  buf[offset] = (val >>> 24) & 0xff;
  buf[offset + 1] = (val >>> 16) & 0xff;
  buf[offset + 2] = (val >>> 8) & 0xff;
  buf[offset + 3] = val & 0xff;
}

function makeChunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  writeU32BE(out, 0, data.length);
  for (let i = 0; i < 4; i++) {
    out[4 + i] = type.charCodeAt(i);
  }
  out.set(data, 8);
  writeU32BE(out, 8 + data.length, crc32(out.subarray(4, 8 + data.length)));
  return out;
}

function encodeRgbaPng(width: number, height: number, rgba: Uint8Array): string {
  const rowLen = 1 + width * 4;
  const raw = new Uint8Array(rowLen * height);
  for (let y = 0; y < height; y++) {
    raw[y * rowLen] = 0;
    raw.set(rgba.subarray(y * width * 4, (y + 1) * width * 4), y * rowLen + 1);
  }

  let s1 = 1;
  let s2 = 0;
  for (let i = 0; i < raw.length; i++) {
    s1 = (s1 + raw[i]) % 65521;
    s2 = (s2 + s1) % 65521;
  }
  const adler = ((s2 << 16) | s1) >>> 0;

  const zlib = new Uint8Array(2 + 5 + raw.length + 4);
  zlib[0] = 0x78;
  zlib[1] = 0x01;
  zlib[2] = 0x01;
  zlib[3] = raw.length & 0xff;
  zlib[4] = (raw.length >>> 8) & 0xff;
  const nlen = ~raw.length & 0xffff;
  zlib[5] = nlen & 0xff;
  zlib[6] = (nlen >>> 8) & 0xff;
  zlib.set(raw, 7);
  writeU32BE(zlib, 7 + raw.length, adler);

  const ihdr = new Uint8Array(13);
  writeU32BE(ihdr, 0, width);
  writeU32BE(ihdr, 4, height);
  ihdr[8] = 8;
  ihdr[9] = 6;

  const sig = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]);
  const cIhdr = makeChunk("IHDR", ihdr);
  const cIdat = makeChunk("IDAT", zlib);
  const cIend = makeChunk("IEND", new Uint8Array(0));

  const png = new Uint8Array(sig.length + cIhdr.length + cIdat.length + cIend.length);
  let pos = 0;
  for (const part of [sig, cIhdr, cIdat, cIend]) {
    png.set(part, pos);
    pos += part.length;
  }

  let bin = "";
  for (let i = 0; i < png.length; i++) {
    bin += String.fromCharCode(png[i]);
  }
  return `data:image/png;base64,${btoa(bin)}`;
}

function blendPixel(rgba: Uint8Array, idx: number, rgb: Rgb, srcA: number): void {
  if (srcA <= 0) return;
  const dstA = rgba[idx + 3] / 255;
  const outA = srcA + dstA * (1 - srcA);
  if (outA <= 0) return;

  rgba[idx] = Math.round((rgb[0] * srcA + rgba[idx] * dstA * (1 - srcA)) / outA);
  rgba[idx + 1] = Math.round((rgb[1] * srcA + rgba[idx + 1] * dstA * (1 - srcA)) / outA);
  rgba[idx + 2] = Math.round((rgb[2] * srcA + rgba[idx + 2] * dstA * (1 - srcA)) / outA);
  rgba[idx + 3] = Math.round(outA * 255);
}

function drawDisc(rgba: Uint8Array, cx: number, cy: number, radius: number, rgb: Rgb): void {
  const x0 = Math.max(0, Math.floor(cx - radius - 1));
  const x1 = Math.min(ICON_SIZE - 1, Math.ceil(cx + radius + 1));
  const y0 = Math.max(0, Math.floor(cy - radius - 1));
  const y1 = Math.min(ICON_SIZE - 1, Math.ceil(cy + radius + 1));

  for (let y = y0; y <= y1; y++) {
    for (let x = x0; x <= x1; x++) {
      const dist = Math.hypot(x + 0.5 - cx, y + 0.5 - cy) - radius;
      const alpha = Math.max(0, Math.min(1, 0.5 - dist));
      blendPixel(rgba, (y * ICON_SIZE + x) * 4, rgb, alpha);
    }
  }
}

function drawArc(
  rgba: Uint8Array,
  cx: number,
  cy: number,
  radius: number,
  halfAngle: number,
  style: StripeStyle,
): void {
  const outer = radius + ARC_HALF_STROKE + 1;
  const x0 = Math.max(0, Math.floor(cx - outer));
  const x1 = Math.min(ICON_SIZE - 1, Math.ceil(cx + outer));
  const y0 = Math.max(0, Math.floor(cy - outer));
  const y1 = Math.min(ICON_SIZE - 1, Math.ceil(cy + outer));

  const endDx = radius * Math.cos(halfAngle);
  const endDy = radius * Math.sin(halfAngle);

  for (let y = y0; y <= y1; y++) {
    const py = y + 0.5;
    const vy = py - cy;
    for (let x = x0; x <= x1; x++) {
      const px = x + 0.5;
      const vx = px - cx;
      const angle = Math.atan2(vy, vx);
      const centerDist =
        Math.abs(angle) <= halfAngle
          ? Math.abs(Math.hypot(vx, vy) - radius)
          : Math.hypot(vx - endDx, Math.abs(vy) - endDy);

      const sdf = centerDist - ARC_HALF_STROKE;
      const cov = Math.max(0, Math.min(1, 0.5 - sdf)) * style.alpha;
      blendPixel(rgba, (y * ICON_SIZE + x) * 4, style.rgb, cov);
    }
  }
}

function buildTrayPng(stripes: readonly [StripeStyle, StripeStyle], dotRgb: Rgb): string {
  const rgba = new Uint8Array(ICON_SIZE * ICON_SIZE * 4);
  drawDisc(rgba, DOT_CX, DOT_CY, DOT_R, dotRgb);
  drawArc(rgba, ARC1_CX, DOT_CY, ARC1_R, ARC1_HALF_ANGLE, stripes[0]);
  drawArc(rgba, ARC2_CX, DOT_CY, ARC2_R, ARC2_HALF_ANGLE, stripes[1]);
  return encodeRgbaPng(ICON_SIZE, ICON_SIZE, rgba);
}

const RECORDING_ICONS: readonly string[] = [
  buildTrayPng(QUIET_STRIPES, RED),
  ...STRIPE_FRAMES.map((s) => buildTrayPng(s, RED)),
];
const TEST_ICONS: readonly string[] = [
  buildTrayPng(QUIET_STRIPES, IDLE_DOT),
  ...STRIPE_FRAMES.map((s) => buildTrayPng(s, IDLE_DOT)),
];

export const ALL_TRAY_METER_ICONS: readonly string[] = [...RECORDING_ICONS, ...TEST_ICONS];

const BUCKET_THRESHOLDS: readonly number[] = [0.025, 1 / 6, 2 / 6, 3 / 6, 4 / 6, 5 / 6];
const BUCKET_HYSTERESIS = 0.02;
const BUCKET_DROP_FLOOR = 0.012;

export function smoothVolume(prev: number, next: number): number {
  const clampedNext = Math.max(0, Math.min(1, next));
  const clampedPrev = Math.max(0, Math.min(1, prev));
  const smoothed =
    clampedNext >= clampedPrev
      ? clampedPrev * 0.35 + clampedNext * 0.65
      : clampedPrev * 0.78 + clampedNext * 0.22;
  return smoothed < 0.008 ? 0 : smoothed;
}

export function quantizeVolume(level: number): number {
  const clamped = Math.max(0, Math.min(1, level));
  if (clamped < 0.02) return 0;
  return Math.min(6, Math.max(1, Math.ceil(clamped * 6)));
}

export function quantizeVolumeWithHysteresis(level: number, prevBucket: number): number {
  const clamped = Math.max(0, Math.min(1, level));
  let raw = 0;
  for (let i = 0; i < BUCKET_THRESHOLDS.length; i++) {
    if (clamped >= BUCKET_THRESHOLDS[i]) {
      raw = i + 1;
    }
  }
  const prev = Math.max(0, Math.min(STRIPE_FRAMES.length, Math.round(prevBucket)));
  if (raw >= prev) {
    return raw;
  }

  let cur = prev;
  while (cur > raw) {
    const floor = cur === 1 ? BUCKET_DROP_FLOOR : BUCKET_THRESHOLDS[cur - 1] - BUCKET_HYSTERESIS;
    if (clamped < floor) {
      cur--;
    } else {
      break;
    }
  }
  return cur;
}

export function trayIconForBucket(
  bucket: number,
  fallbackIcon: ImageAsset | string,
  mode: TrayIconMode | boolean = "idle",
): ImageAsset | string {
  const resolvedMode: TrayIconMode = mode === true ? "recording" : mode === false ? "idle" : mode;
  const b = Math.max(0, Math.min(STRIPE_FRAMES.length, Math.round(bucket)));
  if (resolvedMode === "recording") {
    return RECORDING_ICONS[b];
  }
  if (resolvedMode === "testing") {
    return TEST_ICONS[b];
  }
  return b >= 1 ? TEST_ICONS[b] : fallbackIcon;
}

export function buildTrayTitle(opts: {
  recState: RecState;
  elapsedText: string;
}): TrayTitleRun[] | undefined {
  if (opts.recState === "recording") {
    return [
      { text: "● ", color: "#e5484d" },
      { text: opts.elapsedText },
    ];
  }

  if (opts.recState === "paused") {
    return [
      { text: "● ", color: "#f5a623" },
      { text: opts.elapsedText },
    ];
  }

  return undefined;
}
