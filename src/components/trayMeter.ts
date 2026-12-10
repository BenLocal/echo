import type { ImageAsset } from "nsh";
import type { TrayTitleRun } from "nsh/desktop";
import type { RecState } from "../store/app";

const BAR_X = [3.3, 7.05, 10.8, 14.55, 18.3] as const;

const BUCKET_BAR_HEIGHTS: readonly [number, number, number, number, number][] = [
  [3, 5, 7, 5, 3],
  [4, 8, 10, 8, 4],
  [5, 10, 13, 10, 5],
  [6, 12, 16, 12, 6],
  [8, 14, 18, 14, 8],
  [10, 16, 20, 16, 10],
];

const LEVEL_GLYPHS = ["", "▁▂▁▁", "▁▃▂▁", "▂▅▃▂", "▃▆▄▃", "▄▇▆▄", "▅█▇▅"] as const;

function buildEqualizerSvgDataUri(heights: readonly [number, number, number, number, number]): string {
  const rects = heights
    .map((h, i) => {
      const y = (24 - h) / 2;
      return `<rect x="${BAR_X[i]}" y="${y}" width="2.4" height="${h}" rx="1.2" fill="#000000"/>`;
    })
    .join("");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">${rects}</svg>`;
  return `data:image/svg+xml;base64,${btoa(svg)}`;
}

const TRAY_VOLUME_ICONS: readonly string[] = BUCKET_BAR_HEIGHTS.map(buildEqualizerSvgDataUri);

export function quantizeVolume(level: number): number {
  const clamped = Math.max(0, Math.min(1, level));
  if (clamped < 0.02) return 0;
  return Math.min(6, Math.max(1, Math.ceil(clamped * 6)));
}

export function trayIconForBucket(bucket: number, fallbackIcon: ImageAsset | string): ImageAsset | string {
  if (bucket >= 1 && bucket <= TRAY_VOLUME_ICONS.length) {
    return TRAY_VOLUME_ICONS[bucket - 1];
  }
  return fallbackIcon;
}

export function buildTrayTitle(opts: {
  recState: RecState;
  elapsedText: string;
  audioTestActive: boolean;
  bucket: number;
}): TrayTitleRun[] | undefined {
  const meterColor =
    opts.bucket >= 6 ? "#e5484d" : opts.bucket >= 4 ? "#f5a623" : "#22c55e";
  const glyphs = LEVEL_GLYPHS[opts.bucket] ?? "";

  if (opts.recState === "recording") {
    const runs: TrayTitleRun[] = [
      { text: "● ", color: "#e5484d" },
      { text: opts.elapsedText },
    ];
    if (opts.bucket > 0 && glyphs) {
      runs.push({ text: ` ${glyphs}`, color: meterColor });
    }
    return runs;
  }

  if (opts.recState === "paused") {
    return [
      { text: "● ", color: "#f5a623" },
      { text: opts.elapsedText },
    ];
  }

  if (opts.audioTestActive && opts.bucket > 0 && glyphs) {
    return [{ text: glyphs, color: meterColor }];
  }

  return undefined;
}
