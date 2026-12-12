import type { ImageAsset } from "nsh";
import type { TrayTitleRun } from "nsh/desktop";
import { clamp } from "../store/timeline";
import type { RecState } from "../store/app";

import { ALL_TRAY_METER_ICONS } from "./trayFrames";
export { ALL_TRAY_METER_ICONS };

export type TrayIconMode = "idle" | "recording" | "testing";

const BUCKET_THRESHOLDS: readonly number[] = [0.025, 1 / 6, 2 / 6, 3 / 6, 4 / 6, 5 / 6];
const BUCKET_HYSTERESIS = 0.02;
const BUCKET_DROP_FLOOR = 0.012;

export function smoothVolume(prev: number, next: number): number {
  const clampedNext = clamp(next);
  const clampedPrev = clamp(prev);
  const smoothed =
    clampedNext >= clampedPrev
      ? clampedPrev * 0.35 + clampedNext * 0.65
      : clampedPrev * 0.78 + clampedNext * 0.22;
  return smoothed < 0.008 ? 0 : smoothed;
}

export function quantizeVolume(level: number): number {
  const clamped = clamp(level);
  if (clamped < 0.02) return 0;
  return Math.min(6, Math.max(1, Math.ceil(clamped * 6)));
}

export function quantizeVolumeWithHysteresis(level: number, prevBucket: number): number {
  const clamped = clamp(level);
  let raw = 0;
  for (let i = 0; i < BUCKET_THRESHOLDS.length; i++) {
    if (clamped >= BUCKET_THRESHOLDS[i]) {
      raw = i + 1;
    }
  }
  const prev = clamp(Math.round(prevBucket), BUCKET_THRESHOLDS.length);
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

// Only publish a changed bucket, at most once every 160ms while active.
// A delayed tick uses the most recent measurement, including a return to idle.
export function createTrayMeter(
  publish: (bucket: number) => void,
  now = Date.now,
  schedule = (tick: () => void, ms: number) => {
    const timer = setTimeout(tick, ms);
    return () => clearTimeout(timer);
  },
) {
  let current = 0;
  let next = 0;
  let level = 0;
  let last = -Infinity;
  let cancel: (() => void) | undefined;
  function tick() {
    cancel = undefined;
    if (current === next) return;
    last = now();
    current = next;
    publish(current);
  }
  return (value: number | null) => {
    if (value === null) {
      cancel?.();
      next = level = 0;
      tick();
      last = -Infinity;
      return;
    }
    level = smoothVolume(level, value);
    next = quantizeVolumeWithHysteresis(level, current);
    if (current === next || cancel) return;
    const wait = 160 - (now() - last);
    if (wait > 0) cancel = schedule(tick, wait);
    else tick();
  };
}

export function trayIconForBucket(
  bucket: number,
  fallbackIcon: ImageAsset | string,
  mode: TrayIconMode | boolean = "idle",
): ImageAsset | string {
  const resolvedMode: TrayIconMode = mode === true ? "recording" : mode === false ? "idle" : mode;
  const b = clamp(Math.round(bucket), BUCKET_THRESHOLDS.length);
  if (resolvedMode === "idle" && b === 0) return fallbackIcon;
  return ALL_TRAY_METER_ICONS[b + (resolvedMode === "recording" ? 0 : 7)];
}

export function buildTrayTitle(opts: {
  recState: RecState;
  elapsedText: string;
}): TrayTitleRun[] | undefined {
  if (opts.recState === "idle" || opts.recState === "saving") return undefined;
  const color = opts.recState === "recording" ? "#e5484d" : "#f5a623";
  return [{ text: "● ", color }, { text: opts.elapsedText }];
}
